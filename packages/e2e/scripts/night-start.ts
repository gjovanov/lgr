/**
 * Starts the night's e2e run, once a night (#1023). `e2e-night.yml` runs it:
 *
 *   bun packages/e2e/scripts/night-start.ts              start tonight's night unless it has run
 *   DRY_RUN=true bun packages/e2e/scripts/night-start.ts say what it would do, start nothing
 *
 * A night belongs to a slot, 02:17 UTC of its date. The night is the run of `e2e-nightly.yml` named
 * `Night e2e <date>`. With none, this starts that workflow on master with `night=<date>`, then waits
 * until GitHub lists the run, so that a start right behind this one finds it instead of starting a
 * second night.
 *
 * Two clocks start `e2e-night.yml`: a timer on mars at 02:17 UTC (`infra/ci-runner/night/`), and
 * GitHub's own schedule, which kept no time: from 2026-11-01 to 12-04 it started the night a median
 * 7.4 h late, 22.1 h at the latest, and one night never came. Whichever comes first starts the night.
 */
import { appendFileSync } from 'node:fs'

/** When a night's slot is, UTC. `e2e-night.yml`'s cron and the mars timer say the same. */
export const SLOT_UTC = { hour: 2, minute: 17 }
/**
 * A start this many minutes before a slot already counts as that slot's. A runner whose clock is a
 * little behind mars's would otherwise take 02:16:50 for yesterday's slot, find yesterday's night,
 * and leave tonight's to GitHub's clock, hours late.
 */
export const EARLY_MINUTES = 10
export const NIGHT_WORKFLOW = 'e2e-nightly.yml'
/** What a night runs: master, whichever branch started `e2e-night.yml`. */
export const NIGHT_BRANCH = 'master'
/** The night's name. `e2e-nightly.yml`'s `run-name` makes it from the `night` input. */
export const nightName = (date: string) => `Night e2e ${date}`

/** The date of the night that a start at `now` is for: the latest slot, counting EARLY_MINUTES ahead. */
export function slotOf(now: Date): string {
  const t = new Date(now.getTime() + EARLY_MINUTES * 60_000)
  const slot = new Date(Date.UTC(t.getUTCFullYear(), t.getUTCMonth(), t.getUTCDate(), SLOT_UTC.hour, SLOT_UTC.minute))
  if (slot.getTime() > t.getTime()) slot.setUTCDate(slot.getUTCDate() - 1)
  return slot.toISOString().slice(0, 10)
}

export type Run = { id: number; display_title: string; status: string; conclusion: string | null; html_url: string }

/** The run that is that night, whatever its state: a night that ran, or was cancelled, is not started again. */
export function nightRun(runs: Run[], date: string): Run | undefined {
  return runs.find(r => r.display_title === nightName(date))
}

export type Api = (method: 'GET' | 'POST', path: string, body?: unknown) => Promise<{ status: number; json: unknown }>

/** GitHub's REST API with the job's token. Every call has a deadline. */
export function githubApi(token: string): Api {
  return async (method, path, body) => {
    const res = await fetch(`https://api.github.com${path}`, {
      method,
      headers: {
        authorization: `Bearer ${token}`,
        accept: 'application/vnd.github+json',
        'x-github-api-version': '2022-11-28',
        'user-agent': 'lgr-e2e-night',
        ...(body === undefined ? {} : { 'content-type': 'application/json' }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(30_000),
    })
    const text = await res.text()
    let json: unknown = null
    try {
      json = text ? JSON.parse(text) : null
    } catch {
      json = text.slice(0, 500) // a proxy's error page: said as it came
    }
    return { status: res.status, json }
  }
}

/** The workflow's runs started by a dispatch, newest first. A night is one of them. */
export async function dispatchedRuns(api: Api, repo: string): Promise<Run[]> {
  const { status, json } = await api('GET', `/repos/${repo}/actions/workflows/${NIGHT_WORKFLOW}/runs?event=workflow_dispatch&per_page=100`)
  if (status !== 200) throw new Error(`listing ${NIGHT_WORKFLOW}'s runs answered ${status}: ${JSON.stringify(json)}`)
  return (json as { workflow_runs: Run[] }).workflow_runs
}

export type Outcome =
  | { kind: 'found'; date: string; run: Run }
  | { kind: 'would-start'; date: string }
  | { kind: 'started'; date: string; run: Run }

export async function startNight(opts: {
  api: Api
  repo: string
  now: Date
  dryRun: boolean
  /** How long to wait for GitHub to list the run it was asked for, and how often to look. */
  listWaitMs?: number
  pollMs?: number
  sleep?: (ms: number) => Promise<unknown>
}): Promise<Outcome> {
  const { api, repo, dryRun } = opts
  const sleep = opts.sleep ?? ((ms: number) => Bun.sleep(ms))
  const date = slotOf(opts.now)
  const found = nightRun(await dispatchedRuns(api, repo), date)
  if (found) return { kind: 'found', date, run: found }
  if (dryRun) return { kind: 'would-start', date }

  const { status, json } = await api('POST', `/repos/${repo}/actions/workflows/${NIGHT_WORKFLOW}/dispatches`, {
    ref: NIGHT_BRANCH,
    inputs: { night: date },
  })
  if (status !== 204) throw new Error(`starting ${NIGHT_WORKFLOW} answered ${status}: ${JSON.stringify(json)}`)

  const until = Date.now() + (opts.listWaitMs ?? 180_000)
  for (;;) {
    await sleep(opts.pollMs ?? 5_000)
    const run = nightRun(await dispatchedRuns(api, repo), date)
    if (run) return { kind: 'started', date, run }
    if (Date.now() >= until) {
      throw new Error(`${nightName(date)} was started, but GitHub has not listed it yet: a start right behind this one could start a second night`)
    }
  }
}

/** What happened, in one line: the job's log and its summary. */
export function outcomeLine(o: Outcome): string {
  const name = nightName(o.date)
  if (o.kind === 'found') return `${name} is already ${o.run.status}${o.run.conclusion ? ` (${o.run.conclusion})` : ''}: ${o.run.html_url}. Nothing to start.`
  if (o.kind === 'would-start') return `${name} has not run. A start that is not a dry run would start ${NIGHT_WORKFLOW} on ${NIGHT_BRANCH} with night=${o.date}.`
  return `${name} started: ${o.run.html_url}`
}

if (import.meta.main) {
  const token = process.env.GH_TOKEN
  if (!token) {
    console.error('GH_TOKEN is not set')
    process.exit(2)
  }
  const outcome = await startNight({
    api: githubApi(token),
    repo: process.env.GITHUB_REPOSITORY || 'gjovanov/lgr',
    now: new Date(),
    dryRun: process.env.DRY_RUN === 'true',
  })
  const line = outcomeLine(outcome)
  console.log(line)
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${line}\n`)
}
