import { describe, it, expect } from 'bun:test'
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import {
  EARLY_MINUTES, NIGHT_BRANCH, NIGHT_WORKFLOW, SLOT_UTC, nightName, nightRun, outcomeLine, slotOf, startNight,
  type Api, type Run,
} from '../../../e2e/scripts/night-start'

/**
 * The night's e2e run starts once a night, on time (#1023). GitHub's schedule started it a median
 * 7.4 h late, and once not at all, so two clocks start `e2e-night.yml` (a timer on mars at 02:17 UTC,
 * and GitHub's schedule as the backup), and `night-start.ts` starts the night only if it has not run.
 *
 * Four things must agree and each lives in a file of its own: the slot (the script, the cron, the
 * timer), the night's name (the script and `e2e-nightly.yml`'s `run-name`), the `night` input (the
 * script's dispatch and the workflow's inputs), and that nothing else starts a night.
 */

const ROOT = resolve(import.meta.dir, '../../../..')
/** A file as LF text, whatever the checkout's line endings. */
const text = (p: string) => readFileSync(join(ROOT, p), 'utf8').replace(/\r\n/g, '\n')
const lines = (p: string) => text(p).split('\n')

const run = (id: number, display_title: string, status = 'completed', conclusion: string | null = 'success'): Run =>
  ({ id, display_title, status, conclusion, html_url: `https://github.com/gjovanov/lgr/actions/runs/${id}` })

/** GitHub as a script: what it lists, a dispatch that adds the night `after` lists later, and every call made. */
function fakeGitHub(listed: Run[], opts: { dispatchStatus?: number; listedAfter?: number } = {}) {
  const calls: { method: string; path: string; body?: unknown }[] = []
  let lists = 0
  let started: Run | undefined
  const api: Api = async (method, path, body) => {
    calls.push({ method, path, body })
    if (method === 'POST') {
      const status = opts.dispatchStatus ?? 204
      if (status === 204) started = run(99, nightName((body as { inputs: { night: string } }).inputs.night), 'queued', null)
      return { status, json: status === 204 ? null : { message: 'Unexpected inputs provided: ["night"]' } }
    }
    lists++
    const visible = started && opts.listedAfter !== undefined && lists > opts.listedAfter ? [started] : []
    return { status: 200, json: { workflow_runs: [...visible, ...listed] } }
  }
  return { api, calls }
}
const noWait = () => Promise.resolve()

describe('a start is for the night of the latest slot', () => {
  it('02:17 UTC starts a new night, and anything before it belongs to the night before', () => {
    expect(SLOT_UTC).toEqual({ hour: 2, minute: 17 })
    expect(slotOf(new Date('2026-12-05T02:17:00Z'))).toBe('2026-12-05')
    expect(slotOf(new Date('2026-12-05T23:59:59Z'))).toBe('2026-12-05')
    expect(slotOf(new Date('2026-12-06T00:00:00Z'))).toBe('2026-12-05')
    expect(slotOf(new Date('2026-12-01T01:00:00Z'))).toBe('2026-11-30')
    expect(slotOf(new Date('2027-01-01T00:30:00Z'))).toBe('2026-12-31')
  })

  it('a start a few minutes early counts as that night\'s: a runner\'s clock a little behind does not hand tonight to the backup', () => {
    expect(EARLY_MINUTES).toBe(10)
    expect(slotOf(new Date('2026-12-05T02:16:50Z'))).toBe('2026-12-05')
    expect(slotOf(new Date('2026-12-05T02:07:00Z'))).toBe('2026-12-05')
    expect(slotOf(new Date('2026-12-05T02:06:59Z'))).toBe('2026-12-04')
  })

  it('GitHub\'s backup, 22 h late, is still for the night it was due on, and finds it', async () => {
    // The 12-02 slot's scheduled run came at 12-03 00:23 UTC.
    expect(slotOf(new Date('2026-12-03T00:23:01Z'))).toBe('2026-12-02')
    const gh = fakeGitHub([run(1, nightName('2026-12-02'))])
    const outcome = await startNight({ api: gh.api, repo: 'gjovanov/lgr', now: new Date('2026-12-03T00:23:01Z'), dryRun: false, sleep: noWait })
    expect(outcome.kind).toBe('found')
    expect(gh.calls.filter(c => c.method === 'POST')).toEqual([])
  })
})

describe('the night starts once', () => {
  const now = new Date('2026-12-05T02:17:04Z')

  it('a night that has run, or is running, or was cancelled, is not started again', async () => {
    for (const night of [run(7, nightName('2026-12-05'), 'in_progress', null), run(7, nightName('2026-12-05'), 'completed', 'cancelled')]) {
      const gh = fakeGitHub([night, run(6, nightName('2026-12-04'))])
      const outcome = await startNight({ api: gh.api, repo: 'gjovanov/lgr', now, dryRun: false, sleep: noWait })
      expect(outcome).toEqual({ kind: 'found', date: '2026-12-05', run: night })
      expect(gh.calls.map(c => c.method)).toEqual(['GET'])
    }
  })

  it('with none, it starts the night on master with its date, and returns once GitHub lists it', async () => {
    // Yesterday's night and a run by hand (GitHub's own name for it) are not tonight's.
    const gh = fakeGitHub([run(6, nightName('2026-12-04')), run(5, 'e2e (nightly)')], { listedAfter: 2 })
    const outcome = await startNight({ api: gh.api, repo: 'gjovanov/lgr', now, dryRun: false, sleep: noWait })
    expect(outcome.kind).toBe('started')
    expect(outcome.kind === 'started' && outcome.run.display_title).toBe('Night e2e 2026-12-05')
    const post = gh.calls.filter(c => c.method === 'POST')
    expect(post).toEqual([{
      method: 'POST',
      path: `/repos/gjovanov/lgr/actions/workflows/${NIGHT_WORKFLOW}/dispatches`,
      body: { ref: 'master', inputs: { night: '2026-12-05' } },
    }])
    // It looked until the night was listed: a start right behind it finds it there.
    expect(gh.calls.filter(c => c.method === 'GET').length).toBe(3)
    expect(gh.calls.every(c => c.method === 'POST' || c.path.includes('event=workflow_dispatch'))).toBe(true)
    expect(outcomeLine(outcome)).toBe('Night e2e 2026-12-05 started: https://github.com/gjovanov/lgr/actions/runs/99')
  })

  it('a dry run starts nothing, and says what it would start', async () => {
    const gh = fakeGitHub([run(6, nightName('2026-12-04'))])
    const outcome = await startNight({ api: gh.api, repo: 'gjovanov/lgr', now, dryRun: true, sleep: noWait })
    expect(outcome).toEqual({ kind: 'would-start', date: '2026-12-05' })
    expect(gh.calls.map(c => c.method)).toEqual(['GET'])
    expect(outcomeLine(outcome)).toContain(`would start ${NIGHT_WORKFLOW} on master with night=2026-12-05`)
  })

  it('a start GitHub refuses fails the job, saying what GitHub answered', async () => {
    const gh = fakeGitHub([], { dispatchStatus: 422 })
    let error = ''
    try { await startNight({ api: gh.api, repo: 'gjovanov/lgr', now, dryRun: false, sleep: noWait }) } catch (e) { error = String(e) }
    expect(error).toContain('answered 422')
    expect(error).toContain('Unexpected inputs')
  })

  it('a night GitHub never lists fails the job: a start right behind could start a second one', async () => {
    const gh = fakeGitHub([])
    let error = ''
    try { await startNight({ api: gh.api, repo: 'gjovanov/lgr', now, dryRun: false, sleep: noWait, listWaitMs: 0 }) } catch (e) { error = String(e) }
    expect(error).toContain('Night e2e 2026-12-05 was started, but GitHub has not listed it')
  })

  it('finds a night by its exact name only', () => {
    const runs = [run(3, 'Night e2e 2026-12-05 (again)'), run(2, 'Fix: Night e2e 2026-12-05'), run(1, nightName('2026-12-04'))]
    expect(nightRun(runs, '2026-12-05')).toBeUndefined()
    expect(nightRun(runs, '2026-12-04')?.id).toBe(1)
  })
})

describe('the clocks, the name and the input agree across their files', () => {
  const slot = `${String(SLOT_UTC.hour).padStart(2, '0')}:${String(SLOT_UTC.minute).padStart(2, '0')}:00`

  it('GitHub\'s schedule and the mars timer are both at the slot', () => {
    const cron = lines('.github/workflows/e2e-night.yml').map(l => /^\s+- cron: '(.+)'$/.exec(l)?.[1]).filter(Boolean)
    expect(cron).toEqual([`${SLOT_UTC.minute} ${SLOT_UTC.hour} * * *`])
    const timer = lines('infra/ci-runner/night/lgr-e2e-night.timer').map(l => l.trim())
    expect(timer).toContain(`OnCalendar=*-*-* ${slot} UTC`)
    // A slot missed while mars was down is asked for at boot.
    expect(timer).toContain('Persistent=true')
  })

  it('the timer asks GitHub for e2e-night.yml on master, as the user whose gh is signed in, and asks again when refused', () => {
    const service = lines('infra/ci-runner/night/lgr-e2e-night.service').map(l => l.trim())
    expect(service).toContain('ExecStart=/usr/bin/env gh workflow run e2e-night.yml -R gjovanov/lgr --ref master')
    expect(service).toContain('User=gjovanov')
    expect(service).toContain('Type=oneshot')
    expect(service).toContain('Restart=on-failure')
    expect(service.some(l => /^StartLimitBurst=\d+$/.test(l))).toBe(true)
    expect(text('infra/ci-runner/night/install.sh')).toContain('sudo systemctl enable --now lgr-e2e-night.timer')
  })

  it('a night is named what the script looks for, and only a night is', () => {
    expect(nightName('2026-12-05')).toBe('Night e2e 2026-12-05')
    const runName = lines('.github/workflows/e2e-nightly.yml').find(l => l.startsWith('run-name: '))
    // Any other run keeps GitHub's name: an empty run-name is its default.
    expect(runName).toBe("run-name: ${{ inputs.night && format('Night e2e {0}', inputs.night) || '' }}")
  })

  it('the night workflow takes the night\'s date as the input the script sends, and has no clock of its own', () => {
    const nightly = lines('.github/workflows/e2e-nightly.yml')
    const on = nightly.slice(nightly.indexOf('on:'), nightly.findIndex(l => l.startsWith('concurrency:')))
    // A schedule here would start a second night, hours later, under GitHub's name for it.
    expect(on.some(l => /^\s+schedule:/.test(l))).toBe(false)
    const inputs = on.slice(on.findIndex(l => l.trim() === 'inputs:'))
    expect(inputs.some(l => l.trim() === 'night:')).toBe(true)
    expect(NIGHT_BRANCH).toBe('master')
  })

  it('e2e-night.yml may start a run and nothing more, and a pull request\'s run starts nothing', () => {
    const wf = text('.github/workflows/e2e-night.yml')
    const job = wf.slice(wf.indexOf('\njobs:'))
    expect(job).toContain('      actions: write')
    expect(job.match(/: write$/gm)).toEqual([': write'])
    expect(wf).toContain("DRY_RUN: ${{ github.event_name == 'pull_request' || inputs.dry_run == true }}")
    expect(wf).toContain('run: bun packages/e2e/scripts/night-start.ts')
    // Its sparse checkout carries what the step runs.
    for (const p of ['.bun-version', 'packages/e2e/scripts/night-start.ts']) expect(wf).toContain(`            ${p}\n`)
    // A pull request that changes it proves it.
    for (const p of ['.github/workflows/e2e-night.yml', 'packages/e2e/scripts/night-start.ts']) expect(wf).toContain(`      - '${p}'`)
    // Two real starts at once wait for each other; neither cancels the other.
    expect(wf).toContain("cancel-in-progress: ${{ github.event_name == 'pull_request' }}")
  })
})
