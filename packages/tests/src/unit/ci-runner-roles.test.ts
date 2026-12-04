import { describe, it, expect } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { ROLES, planRoles, poolOf, type Runner, type State } from '../../../../infra/ci-runner/roles/runner-roles'

/**
 * The CI runners' roles (infra/ci-runner/README.md, "Roles"). Each self-hosted Linux job names the
 * role it needs, `lgr-suite`, `lgr-light` or `lgr-e2e`, and a reconciler on mars decides which
 * runner carries which role label: the role's homes (for `lgr-e2e`, ONE of them), and while no home
 * is up, every runner of the pool (for `lgr-e2e`, its home still, so that its jobs wait).
 */

const ROOT = resolve(import.meta.dir, '../../../..')
const text = (p: string) => readFileSync(join(ROOT, p), 'utf8')
const LINUX = poolOf('["self-hosted","lgr-linux"]')
const MARS_ONLY = poolOf('["self-hosted","lgr-mars"]')
const JUPITER_ONLY = poolOf('["self-hosted","lgr-jupiter"]')
const SUITE = 'lgr-suite'
const LIGHT = 'lgr-light'
const E2E = 'lgr-e2e'
const ROLE_LABELS = [SUITE, LIGHT, E2E]

function runner(id: number, name: string, host: string, roles: string[], status = 'online'): Runner {
  return { id, name, status, busy: false, labels: ['self-hosted', 'Linux', 'X64', 'lgr-linux', host, ...roles] }
}
/** The three runners with every role at home: the suite on jupiter, the light jobs on the mars pair, the e2e on mars-lgr-2. */
function fleet(roles: { jupiter?: string[]; mars1?: string[]; mars2?: string[] } = {}): Runner[] {
  return [
    runner(23, 'jupiter-lgr-1', 'lgr-jupiter', roles.jupiter ?? [SUITE]),
    runner(21, 'mars-lgr-1', 'lgr-mars', roles.mars1 ?? [LIGHT]),
    runner(22, 'mars-lgr-2', 'lgr-mars', roles.mars2 ?? [LIGHT, E2E]),
  ]
}
const holders = (runners: Runner[], role: string) => runners.filter(r => r.labels.includes(role)).map(r => r.name).sort()
function apply(runners: Runner[], changes: { id: number; add: string[]; remove: string[] }[]) {
  for (const c of changes) {
    const r = runners.find(x => x.id === c.id)!
    r.labels = [...r.labels.filter(l => !c.remove.includes(l)), ...c.add]
  }
}

/**
 * Ticks every 30 s from 0 to `until`, as the timer runs them, each applying its changes the way
 * the API would. `status(t, name)` is what GitHub says of a runner at that tick.
 */
function run(runners: Runner[], status: (t: number, name: string) => string, until: number, opts: { pool?: string[] | null; down?: (t: number) => string[] } = {}) {
  let state: State | null = null
  const log: string[] = []
  for (let t = 0; t <= until; t += 30) {
    for (const r of runners) r.status = status(t, r.name)
    const plan = planRoles({ runners, pool: opts.pool === undefined ? LINUX : opts.pool, state, now: t, down: opts.down?.(t) })
    state = plan.state
    apply(runners, plan.changes)
    for (const c of plan.changes) log.push(`${t} ${c.name}${c.add.map(l => ` +${l}`).join('')}${c.remove.map(l => ` -${l}`).join('')}`)
  }
  return log
}
const offline = (who: string, from: number, to: number) => (t: number, name: string) =>
  name === who && t >= from && t < to ? 'offline' : 'online'

describe('the role reconciler', () => {
  it('reads LGR_LINUX_RUNNER as a pool only when it names self-hosted runners', () => {
    expect(poolOf('["self-hosted","lgr-linux"]')).toEqual(['self-hosted', 'lgr-linux'])
    expect(poolOf('"ubuntu-24.04"')).toBeNull()
    expect(poolOf('["ubuntu-24.04"]')).toBeNull()
    expect(poolOf('lgr-linux')).toBeNull()
    expect(poolOf('')).toBeNull()
    expect(poolOf(undefined)).toBeNull()
  })

  it('changes nothing while every role is at home', () => {
    expect(planRoles({ runners: fleet(), pool: LINUX, now: 1000 }).changes).toEqual([])
  })

  it('puts each role at home on its first tick, the e2e on the first mars runner by name', () => {
    const changes = planRoles({ runners: fleet({ jupiter: [], mars1: [], mars2: [] }), pool: LINUX, now: 1000 }).changes
    expect(changes).toEqual([
      { id: 23, name: 'jupiter-lgr-1', add: [SUITE], remove: [] },
      { id: 21, name: 'mars-lgr-1', add: [LIGHT, E2E], remove: [] },
      { id: 22, name: 'mars-lgr-2', add: [LIGHT], remove: [] },
    ])
  })

  it('gives the suite to every runner after jupiter is offline a minute, and takes it back two minutes after it returns', () => {
    const runners = fleet()
    expect(run(runners, offline('jupiter-lgr-1', 300, 900), 1500)).toEqual([
      '360 mars-lgr-1 +lgr-suite',
      '360 mars-lgr-2 +lgr-suite',
      '1020 mars-lgr-1 -lgr-suite',
      '1020 mars-lgr-2 -lgr-suite',
    ])
    expect(holders(runners, SUITE)).toEqual(['jupiter-lgr-1'])
  })

  it('does not move a role for a blip: a runner updating itself is offline for seconds', () => {
    expect(run(fleet(), offline('jupiter-lgr-1', 300, 360), 900)).toEqual([])
    expect(run(fleet(), offline('mars-lgr-2', 300, 360), 900)).toEqual([])
  })

  it('does not hand the suite back to a guest that keeps dying', () => {
    const flapping = (t: number, name: string) => !name.startsWith('jupiter') || t < 300 || (t >= 600 && t < 690) || t >= 990 ? 'online' : 'offline'
    // Online 600..660 is less than the two minutes a returning home must stay.
    expect(run(fleet(), flapping, 1500)).toEqual([
      '360 mars-lgr-1 +lgr-suite',
      '360 mars-lgr-2 +lgr-suite',
      '1110 mars-lgr-1 -lgr-suite',
      '1110 mars-lgr-2 -lgr-suite',
    ])
  })

  it('moves the e2e role to the other mars runner when the one that has it is down, and leaves it there', () => {
    const runners = fleet()
    expect(run(runners, offline('mars-lgr-2', 300, 900), 1500)).toEqual([
      '360 mars-lgr-1 +lgr-e2e',
      '360 mars-lgr-2 -lgr-e2e',
    ])
    expect(holders(runners, E2E)).toEqual(['mars-lgr-1'])
    expect(holders(runners, LIGHT)).toEqual(['mars-lgr-1', 'mars-lgr-2'])
  })

  it('leaves the e2e role where it is while both mars runners are down: its jobs wait rather than hold the suite\'s runner', () => {
    const marsDown = (t: number, name: string) => name.startsWith('mars') && t >= 300 && t < 900 ? 'offline' : 'online'
    const runners = fleet()
    expect(run(runners, marsDown, 1500)).toEqual([
      '360 jupiter-lgr-1 +lgr-light',
      '1020 jupiter-lgr-1 -lgr-light',
    ])
    expect(holders(runners, E2E)).toEqual(['mars-lgr-2'])
  })

  it('believes GitHub on the first tick after a gap: a runner offline then is down at once', () => {
    const runners = fleet()
    const state: State = { at: 0, runners: Object.fromEntries(runners.map(r => [r.name, { online: true, since: 0, up: true }])) }
    runners[0].status = 'offline'
    const late = planRoles({ runners, pool: LINUX, state, now: 1000 })
    expect(late.changes.map(c => `${c.name} +${c.add}`)).toEqual(['mars-lgr-1 +lgr-suite', 'mars-lgr-2 +lgr-suite'])
    // A tick 30 s after the last one waits the minute instead.
    expect(planRoles({ runners, pool: LINUX, state: { ...state, at: 970 }, now: 1000 }).changes).toEqual([])
  })

  it('hands the light role over at once when mars is going down, and takes it back when that time is up', () => {
    const runners = fleet()
    const log = run(runners, () => 'online', 900, { down: t => (t >= 300 && t < 600 ? ['lgr-mars'] : []) })
    expect(log).toEqual(['300 jupiter-lgr-1 +lgr-light', '600 jupiter-lgr-1 -lgr-light'])
    expect(holders(runners, E2E)).toEqual(['mars-lgr-2'])
  })

  it('takes jupiter out of service when LGR_LINUX_RUNNER names the mars pair alone', () => {
    const changes = planRoles({ runners: fleet(), pool: MARS_ONLY, now: 1000 }).changes
    expect(changes).toEqual([
      { id: 23, name: 'jupiter-lgr-1', add: [], remove: [SUITE] },
      { id: 21, name: 'mars-lgr-1', add: [SUITE], remove: [] },
      { id: 22, name: 'mars-lgr-2', add: [SUITE], remove: [] },
    ])
  })

  it('gives jupiter every role when the pool is jupiter alone: no job waits for a host taken out of service', () => {
    const changes = planRoles({ runners: fleet(), pool: JUPITER_ONLY, now: 1000 }).changes
    expect(changes).toEqual([
      { id: 23, name: 'jupiter-lgr-1', add: [LIGHT, E2E], remove: [] },
      { id: 21, name: 'mars-lgr-1', add: [], remove: [LIGHT] },
      { id: 22, name: 'mars-lgr-2', add: [], remove: [LIGHT, E2E] },
    ])
  })

  it('touches no label while the Linux jobs run hosted', () => {
    expect(planRoles({ runners: fleet({ jupiter: [LIGHT], mars1: [SUITE, E2E] }), pool: null, now: 1000 }).changes).toEqual([])
  })

  // Every combination of three runners online or offline, the role labels each carries, a host
  // going down and three pools. Each role's carriers after one tick, said once more here; then
  // what must hold whatever the rule says, and that the next tick changes nothing.
  it('gives each role to exactly the runners its rule names, touches no other label, and settles in one tick', () => {
    const subsets = Array.from({ length: 8 }, (_, m) => ROLE_LABELS.filter((_, b) => m & (1 << b)))
    const byName = (a: Runner, b: Runner) => (a.name < b.name ? -1 : 1)
    let cases = 0
    for (const pool of [LINUX, MARS_ONLY, JUPITER_ONLY])
      for (const down of [[], ['lgr-mars']])
        for (let s = 0; s < 8; s++)
          for (let l = 0; l < 512; l++) {
            const runners = fleet().map((r, i) => ({
              ...r,
              status: s & (1 << i) ? 'online' : 'offline',
              labels: [...r.labels.filter(x => !ROLE_LABELS.includes(x)), 'lgr-probe', ...subsets[(l >> (3 * i)) & 7]],
            }))
            const before = runners.map(r => ({ ...r, labels: [...r.labels] }))
            const up = (r: Runner) => r.status === 'online' && !r.labels.some(x => down.includes(x))
            const members = before.filter(r => pool!.every(x => r.labels.includes(x)))
            const plan = planRoles({ runners, pool, now: 1000, down })
            for (const c of plan.changes) for (const x of [...c.add, ...c.remove]) expect(ROLE_LABELS).toContain(x)
            apply(runners, plan.changes)

            for (const role of ROLES) {
              const homes = members.filter(r => r.labels.some(x => role.homes.includes(x))).sort(byName)
              const upHomes = homes.filter(up)
              const one = (list: Runner[]) => [list.find(r => r.labels.includes(role.label)) ?? list[0]]
              const expected = upHomes.length ? (role.one ? one(upHomes) : homes)
                : role.noneUp === 'wait' && homes.length ? (role.one ? one(homes) : homes)
                : members
              const carriers = holders(runners, role.label)
              expect({ role: role.label, carriers }).toEqual({ role: role.label, carriers: expected.map(r => r.name).sort() })
              // Whatever the rule: a role with a home up is carried by homes only, and by an up one.
              if (upHomes.length) {
                expect(carriers.every(n => homes.some(h => h.name === n))).toBe(true)
                expect(carriers.some(n => upHomes.some(h => h.name === n))).toBe(true)
              }
              if (role.one && homes.length) expect(carriers.length).toBe(1)
            }
            // The suite's runner never carries the e2e role while the pool has a mars runner.
            if (members.some(r => r.name.startsWith('mars'))) expect(holders(runners, E2E)).not.toContain('jupiter-lgr-1')
            expect(runners.every(r => r.labels.includes('lgr-probe'))).toBe(true)
            expect(planRoles({ runners, pool, now: 1000, down, state: plan.state }).changes).toEqual([])
            cases++
          }
    expect(cases).toBe(24576)
  })
})

describe('each self-hosted Linux job names its role', () => {
  const route = (role: 'SUITE' | 'LIGHT' | 'E2E') =>
    `runs-on: \${{ fromJSON(github.event.pull_request.head.repo.fork && '"ubuntu-24.04"' || contains(vars.LGR_LINUX_RUNNER, 'self-hosted') && vars.LGR_${role}_RUNNER || vars.LGR_LINUX_RUNNER || '"ubuntu-24.04"') }}`
  /** The `runs-on:` of a job, by the job's key. */
  function runsOn(file: string, job: string): string {
    const lines = text(file).split(/\r?\n/)
    const start = lines.indexOf(`  ${job}:`)
    if (start < 0) throw new Error(`${file} has no job ${job}`)
    return lines.slice(start + 1).find(l => /^ {4}runs-on: /.test(l))!.trim()
  }

  it('the suite reads LGR_SUITE_RUNNER', () => {
    expect(runsOn('.github/workflows/ci.yml', 'test-shard')).toBe(route('SUITE'))
  })

  it('the builds, the type-check and the smoke read LGR_LIGHT_RUNNER', () => {
    expect(runsOn('.github/workflows/ci.yml', 'build')).toBe(route('LIGHT'))
    expect(runsOn('.github/workflows/ci.yml', 'typecheck')).toBe(route('LIGHT'))
    expect(runsOn('.github/workflows/e2e-smoke.yml', 'smoke')).toBe(route('LIGHT'))
  })

  it('the night\'s Playwright suite reads LGR_E2E_RUNNER', () => {
    expect(runsOn('.github/workflows/e2e-nightly.yml', 'e2e')).toBe(route('E2E'))
  })

  it('no other job reads LGR_LINUX_RUNNER for its runner, except the aggregate that only runs hosted', () => {
    const plain = "runs-on: ${{ fromJSON(github.event.pull_request.head.repo.fork && '\"ubuntu-24.04\"' || vars.LGR_LINUX_RUNNER || '\"ubuntu-24.04\"') }}"
    const workflows = ['ci.yml', 'e2e-nightly.yml', 'e2e-smoke.yml', 'desktop-ci.yml', 'desktop-dry-build.yml', 'desktop-promote.yml',
      'desktop-release.yml', 'server-release.yml', 'signing-smoke.yml']
    const roles = (['SUITE', 'LIGHT', 'E2E'] as const).map(route)
    const found = workflows.flatMap(w => text(`.github/workflows/${w}`).split(/\r?\n/)
      .filter(l => /^\s+runs-on: .*LGR_LINUX_RUNNER/.test(l) && !roles.includes(l.trim()))
      .map(l => `${w}: ${l.trim()}`))
    expect(found).toEqual([`ci.yml: ${plain}`])
    expect(runsOn('.github/workflows/ci.yml', 'test')).toBe(plain)
  })
})

describe('the reconciler on mars', () => {
  const unit = (name: string) => text(`infra/ci-runner/roles/${name}`)

  it('ticks every 30 seconds, as the user whose gh is signed in, with a state directory', () => {
    expect(unit('lgr-ci-roles.timer')).toContain('OnUnitActiveSec=30s')
    const service = unit('lgr-ci-roles.service')
    expect(service).toContain('Type=oneshot')
    expect(service).toMatch(/^User=\S+$/m)
    expect(service).toContain('StateDirectory=lgr-ci-roles')
    expect(service).toMatch(/^ExecStart=\S+\/bun \/opt\/lgr-ci-roles\/runner-roles\.ts$/m)
  })

  it('hands mars\'s roles over as mars shuts down, and only then', () => {
    const handover = unit('lgr-ci-roles-handover.service')
    expect(handover).toContain('RemainAfterExit=yes')
    expect(handover).toMatch(/^ExecStop=\S+\/bun \/opt\/lgr-ci-roles\/runner-roles\.ts --host-down lgr-mars --for 600 --only-at-shutdown$/m)
    // Stopped at shutdown BEFORE what it needs, and AFTER the reconciler's own tick.
    expect(handover).toMatch(/^After=.*network-online\.target.*docker\.service.*dbus\.service/m)
    expect(handover).toContain('Before=lgr-ci-roles.service lgr-ci-roles.timer')
    // A restart is a stop: the installer only ever starts it.
    expect(unit('install.sh')).not.toMatch(/restart lgr-ci-roles-handover/)
    expect(unit('install.sh')).toContain('sudo systemctl start lgr-ci-roles-handover.service')
  })

  it('dry-runs the checkout\'s script and copies nothing: the timer runs whatever is in /opt at its next tick', () => {
    const install = unit('install.sh')
    const dry = install.search(/^if \[ "\$\{1:-\}" = --dry-run \]; then$/m)
    expect(dry).toBeGreaterThan(-1)
    expect(dry).toBeLessThan(install.indexOf('sudo install'))
    expect(install).toContain('exec "$HOME/.bun/bin/bun" "$here/runner-roles.ts" --dry-run')
  })
})
