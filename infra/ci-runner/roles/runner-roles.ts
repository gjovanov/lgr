#!/usr/bin/env bun
/**
 * Which self-hosted runner takes which CI job: the ROLE labels, and the reconciler that keeps them
 * right. It runs every 30 s on mars (lgr-ci-roles.timer); infra/ci-runner/README.md, "Roles".
 *
 * Why roles. The suite (`test (ubuntu)`) is CPU-bound, ~75 worker-minutes on 8 Bun workers, and it
 * took 4.3 min on the jupiter runner against 9.9 on a mars one (medians, 2026-11-20 to 12-04),
 * 13.9 at the 90th percentile when both mars runners worked at once. The light jobs gain far less
 * from the faster host (`build + clippy` 3.7 against 5.0 min). With any runner taking any job, a
 * pull request's suite landed on mars two times in three, and its wall clock was 10.1 / 25.0 min
 * (p50 / p90; 28 % of it waiting for a runner). Those 239 runs replayed on the same three runners:
 * 5.9 / 15.0 with the suite on jupiter and the light jobs on mars, 7.2 / 19.7 with the suite in
 * three shards, and worse at every threshold tried when a suite that had waited went to mars (a
 * mars suite is long, and it takes the runner a light job needed).
 *
 * The night's Playwright suite (e2e-nightly.yml, ~40 min on mars) has a role of its own, carried by
 * ONE mars runner. On either of them, two at once (a session's dispatches come in threes) held both,
 * and every build and type-check waited behind them: the same weeks replayed with the e2e jobs gave
 * 6.6 / 66.1 that way, 6.5 / 27.4 with one runner for it, 6.4 / 28.7 with any runner (on jupiter it
 * holds the suite's runner for half an hour).
 *
 * So the workflows name a role, never a host (`LGR_SUITE_RUNNER` = ["self-hosted","lgr-suite"],
 * `LGR_LIGHT_RUNNER` = ["self-hosted","lgr-light"], `LGR_E2E_RUNNER` = ["self-hosted","lgr-e2e"]),
 * and this decides who carries each role label:
 * - a role's HOMES carry it (`ROLES`): the suite on jupiter, the light jobs on the mars pair, the
 *   e2e on ONE mars runner, the one that has it as long as that one is up;
 * - while no home of a role is up, EVERY runner of the pool carries it, so no job waits for a host
 *   that is gone (the jupiter guest is the first thing its host's OOM killer takes). Except the e2e
 *   role: its jobs wait for mars rather than hold the suite's runner;
 * - the pool is what `LGR_LINUX_RUNNER` names. `["self-hosted","lgr-mars"]` still takes jupiter out
 *   of service, as it always did: its role moves to the mars runners at the next tick.
 *
 * GitHub matches a waiting job to a runner's labels each time a runner asks for work, so a label
 * added here starts a job that is already queued: 41 s after the call on 2026-12-04 (run
 * 47422461023), with no re-run. Taking a label from a runner that is running such a job leaves the
 * job alone.
 *
 *   bun runner-roles.ts                      one tick: read, decide, apply
 *   bun runner-roles.ts --dry-run            say what a tick would change, change nothing
 *   bun runner-roles.ts --host-down lgr-mars [--for 600] [--only-at-shutdown]
 *                                            this host is going down: its runners count as down
 *                                            for that long, then a tick. lgr-ci-roles-handover
 *                                            runs it as the host shuts down, and with the last
 *                                            flag a stop of that unit by hand hands nothing over
 *
 * It only ever adds or removes the labels in `ROLES`. A runner's other labels are never touched,
 * and when it cannot read GitHub it changes nothing: the labels stay as they are, which is the
 * steady state (every role at home) almost all of the time.
 */
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { join } from 'node:path'

export interface Runner { id: number; name: string; status: string; busy: boolean; labels: string[] }
/**
 * Where a role belongs. Its HOMES are the pool's runners with one of `homes` (a host label).
 * - `one`: ONE home carries it, not all of them: the one that has it while it is up, else the first
 *   up home by name. For a job two of which must not hold a host at once.
 * - `noneUp`: while no home is up, every runner of the pool carries it (`pool`, the default), or the
 *   homes keep it, so that its jobs wait for them (`wait`). With no home in the pool at all, the
 *   pool carries it either way: no home would ever come back for those jobs.
 */
export interface Role { label: string; homes: string[]; one?: boolean; noneUp?: 'pool' | 'wait' }

/** Each role's label, and where it belongs. A new fast host goes in the suite's `homes`. */
export const ROLES: readonly Role[] = [
  { label: 'lgr-suite', homes: ['lgr-jupiter'] },
  { label: 'lgr-light', homes: ['lgr-mars'] },
  // One night's suite at a time, never on the suite's runner: one that waits out a mars reboot
  // costs nobody anything, one on jupiter holds every pull request's suite for half an hour.
  { label: 'lgr-e2e', homes: ['lgr-mars'], one: true, noneUp: 'wait' },
]

/**
 * What a tick remembers of a runner: what GitHub last said (`online`), since when, and whether it
 * counts as up. GitHub's status alone would move a role on a blip (a runner updating itself is
 * offline for seconds): a runner counts as down after `downAfterS` offline, and as up again only
 * after `upAfterS` online, so a guest that keeps dying does not keep pulling the suite back.
 */
export interface Seen { online: boolean; since: number; up: boolean }
export type Health = Record<string, Seen>
/** What a tick leaves for the next. `at` is when; older than `staleAfterS` (mars was down, GitHub unreachable), it is forgotten. */
export interface State { at: number; runners: Health }
export interface Damping { downAfterS: number; upAfterS: number; staleAfterS: number }
export const DAMPING: Damping = { downAfterS: 60, upAfterS: 120, staleAfterS: 300 }

export interface PlanInput {
  runners: Runner[]
  /** The labels `LGR_LINUX_RUNNER` names, or null when it names no self-hosted pool: then no label is touched. */
  pool: string[] | null
  /** What the previous tick left. */
  state?: State | null
  /** Seconds. */
  now: number
  /** Host labels whose runners count as down whatever GitHub says: a host that is shutting down. */
  down?: string[]
}
export interface Change { id: number; name: string; add: string[]; remove: string[] }
export interface Plan { changes: Change[]; state: State; notes: string[] }

/**
 * `LGR_LINUX_RUNNER` as a pool: a JSON array that names `self-hosted`. A hosted label, an unset or
 * an unreadable variable is no pool, and then the workflows do not read the role variables either.
 */
export function poolOf(variable: string | null | undefined): string[] | null {
  if (!variable) return null
  let value: unknown
  try {
    value = JSON.parse(variable)
  } catch (err) {
    void err // `"ubuntu-24.04"` parses; a bare label does not, and is no pool either.
    return null
  }
  if (!Array.isArray(value) || !value.every(l => typeof l === 'string') || !value.includes('self-hosted')) return null
  return value as string[]
}

/** Each runner's health after this tick, from what GitHub says now and what the last tick saw. */
export function observe(runners: Runner[], state: State | null | undefined, now: number, damping: Damping = DAMPING): { health: Health; notes: string[] } {
  const prevAll = state && now - state.at <= damping.staleAfterS ? state.runners : {}
  const health: Health = {}
  const notes: string[] = []
  for (const r of runners) {
    const online = r.status === 'online'
    const prev = prevAll[r.name]
    // First sight (a new runner, the first tick, or the first after a gap): believe GitHub.
    const seen: Seen = !prev ? { online, since: now, up: online }
      : prev.online !== online ? { online, since: now, up: prev.up }
      : { ...prev }
    if (seen.up && !seen.online && now - seen.since >= damping.downAfterS) seen.up = false
    if (!seen.up && seen.online && now - seen.since >= damping.upAfterS) seen.up = true
    if (prev && prev.up !== seen.up) notes.push(`${r.name}: ${seen.up ? 'up again' : 'down'} (${online ? 'online' : 'offline'} for ${now - seen.since} s)`)
    health[r.name] = seen
  }
  return { health, notes }
}

export function planRoles(input: PlanInput, damping: Damping = DAMPING): Plan {
  const { runners, pool, now } = input
  const { health, notes } = observe(runners, input.state, now, damping)
  const state: State = { at: now, runners: health }
  if (!pool) return { changes: [], state, notes: [...notes, 'LGR_LINUX_RUNNER names no self-hosted pool: no label touched'] }

  const down = new Set(input.down ?? [])
  const isUp = (r: Runner) => health[r.name].up && !r.labels.some(l => down.has(l))
  const members = runners.filter(r => pool.every(l => r.labels.includes(l)))
  const want = new Map(runners.map(r => [r.id, new Set<string>()]))
  for (const role of ROLES) {
    const homes = members.filter(r => r.labels.some(l => role.homes.includes(l))).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
    // ONE of them: the one that has the label (it stays put), else the first by name.
    const oneOf = (list: Runner[]) => [list.find(r => r.labels.includes(role.label)) ?? list[0]]
    const upHomes = homes.filter(isUp)
    let holders: Runner[]
    if (upHomes.length) {
      // A home that is down keeps the label while another home is up: offline, it takes no job.
      // A role carried by one home moves off it, to a home that can take the job.
      holders = role.one ? oneOf(upHomes) : homes
    } else if (role.noneUp === 'wait' && homes.length) {
      holders = role.one ? oneOf(homes) : homes
      notes.push(`${role.label}: ${homes.map(r => r.name).join(', ')} down: its jobs wait for ${holders.map(r => r.name).join(', ')}`)
    } else {
      holders = members
      const why = homes.length ? `${homes.map(r => r.name).join(', ')} down` : 'no home in the pool'
      notes.push(`${role.label}: ${why}: every runner of the pool carries it`)
    }
    for (const r of holders) want.get(r.id)!.add(role.label)
  }

  const roleLabels = new Set(ROLES.map(r => r.label))
  const changes: Change[] = []
  for (const r of runners) {
    const have = r.labels.filter(l => roleLabels.has(l))
    const wanted = want.get(r.id)!
    const add = [...wanted].filter(l => !have.includes(l))
    const remove = have.filter(l => !wanted.has(l))
    if (add.length || remove.length) changes.push({ id: r.id, name: r.name, add, remove })
  }
  return { changes, state, notes }
}

// ── The tick: GitHub in, labels out ────────────────────────────────────────────────────────────

const REPO = process.env.LGR_CI_ROLES_REPO || 'gjovanov/lgr'
/** systemd's StateDirectory= sets STATE_DIRECTORY; by hand, the same directory when it exists. */
const STATE_DIR = process.env.STATE_DIRECTORY
  || (existsSync('/var/lib/lgr-ci-roles') ? '/var/lib/lgr-ci-roles' : join(homedir(), '.local', 'state', 'lgr-ci-roles'))

interface HostDown { labels: string[]; until: number }

function readJson<T>(file: string): T | null {
  try {
    return JSON.parse(readFileSync(file, 'utf8')) as T
  } catch (err) {
    // None before the first tick. A torn write cannot happen: every write is a rename.
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT') console.error(`ignoring ${file}: ${String(err)}`)
    return null
  }
}

function writeJson(file: string, value: unknown) {
  mkdirSync(STATE_DIR, { recursive: true })
  writeFileSync(`${file}.tmp`, JSON.stringify(value))
  renameSync(`${file}.tmp`, file)
}

function token(): string {
  if (process.env.GH_TOKEN) return process.env.GH_TOKEN
  const p = Bun.spawnSync(['gh', 'auth', 'token'], { stderr: 'pipe' })
  const out = p.stdout.toString().trim()
  if (p.exitCode !== 0 || !out) throw new Error(`gh auth token: ${p.stderr.toString().trim() || `exit ${p.exitCode}`}`)
  return out
}

function api(tok: string, method: string, path: string, body?: unknown): Promise<Response> {
  return fetch(`https://api.github.com/repos/${REPO}/${path}`, {
    method,
    headers: {
      Authorization: `Bearer ${tok}`,
      Accept: 'application/vnd.github+json',
      'X-GitHub-Api-Version': '2022-11-28',
      'User-Agent': 'lgr-ci-roles',
      ...(body ? { 'Content-Type': 'application/json' } : {}),
    },
    body: body ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(15_000),
  })
}

async function must(res: Promise<Response>, what: string): Promise<Response> {
  const r = await res
  if (!r.ok) throw new Error(`${what}: HTTP ${r.status} ${(await r.text()).slice(0, 200)}`)
  return r
}

function argsOf(argv: string[]) {
  const value = (flag: string) => {
    const i = argv.indexOf(flag)
    return i >= 0 ? argv[i + 1] : undefined
  }
  const hostDown = value('--host-down')
  if (argv.includes('--host-down') && !hostDown) throw new Error('--host-down needs a host label, e.g. lgr-mars')
  const forS = Number(value('--for') ?? 600)
  if (!Number.isFinite(forS) || forS <= 0) throw new Error('--for needs a number of seconds')
  return { dryRun: argv.includes('--dry-run'), hostDown, forS, onlyAtShutdown: argv.includes('--only-at-shutdown') }
}

async function main() {
  const { dryRun, hostDown, forS, onlyAtShutdown } = argsOf(process.argv.slice(2))
  if (onlyAtShutdown) {
    // "stopping" from the moment a shutdown or reboot is queued until the end.
    const system = Bun.spawnSync(['systemctl', 'is-system-running']).stdout.toString().trim()
    if (system !== 'stopping') {
      console.log(`the system is ${system || 'unknown'}, not shutting down: no handover`)
      return
    }
  }
  const now = Math.floor(Date.now() / 1000)
  const hostDownFile = join(STATE_DIR, 'host-down.json')
  const stateFile = join(STATE_DIR, 'state.json')

  if (hostDown && !dryRun) {
    writeJson(hostDownFile, { labels: [hostDown], until: now + forS } satisfies HostDown)
    console.log(`${hostDown} is going down: its runners count as down until ${new Date((now + forS) * 1000).toISOString()}`)
  }
  const recorded = readJson<HostDown>(hostDownFile)
  const down = [...new Set([...(recorded && recorded.until > now ? recorded.labels : []), ...(hostDown ? [hostDown] : [])])]

  const tok = token()
  const list = await (await must(api(tok, 'GET', 'actions/runners?per_page=100'), 'list runners')).json() as {
    runners: { id: number; name: string; status: string; busy: boolean; labels: { name: string }[] }[]
  }
  const runners: Runner[] = list.runners.map(r => ({ id: r.id, name: r.name, status: r.status, busy: r.busy, labels: r.labels.map(l => l.name) }))
  const variable = await api(tok, 'GET', 'actions/variables/LGR_LINUX_RUNNER')
  if (!variable.ok && variable.status !== 404) throw new Error(`read LGR_LINUX_RUNNER: HTTP ${variable.status}`)
  const pool = variable.ok ? poolOf(((await variable.json()) as { value: string }).value) : null

  const plan = planRoles({ runners, pool, state: readJson<State>(stateFile), now, down })
  for (const n of plan.notes) console.log(n)
  if (dryRun) {
    for (const r of runners) console.log(`  ${r.name} (${r.id}): ${r.status}${r.busy ? ', busy' : ''}; ${r.labels.join(',')}`)
    for (const c of plan.changes) console.log(`would change ${c.name}:${c.add.map(l => ` +${l}`).join('')}${c.remove.map(l => ` -${l}`).join('')}`)
    console.log(`pool ${pool ? JSON.stringify(pool) : 'none'}; down ${down.join(',') || 'none'}; ${plan.changes.length} change(s)`)
    return
  }
  // Before the changes: a change that fails is tried again next tick, and the damping clock runs on.
  writeJson(stateFile, plan.state)
  for (const c of plan.changes) {
    console.log(`${c.name}:${c.add.map(l => ` +${l}`).join('')}${c.remove.map(l => ` -${l}`).join('')}`)
    if (c.add.length) await must(api(tok, 'POST', `actions/runners/${c.id}/labels`, { labels: c.add }), `add ${c.add.join(',')} to ${c.name}`)
    for (const l of c.remove) {
      const r = await api(tok, 'DELETE', `actions/runners/${c.id}/labels/${encodeURIComponent(l)}`)
      // 404: not there any more (a person, or a tick still running, took it first).
      if (!r.ok && r.status !== 404) throw new Error(`remove ${l} from ${c.name}: HTTP ${r.status}`)
    }
  }
}

if (import.meta.main) {
  try {
    await main()
  } catch (err) {
    console.error(`lgr-ci-roles: ${err instanceof Error ? err.message : String(err)}`)
    process.exit(1)
  }
}
