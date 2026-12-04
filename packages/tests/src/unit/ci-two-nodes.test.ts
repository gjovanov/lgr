import { describe, it, expect } from 'bun:test'
import { readdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

/**
 * The build job's "Two nodes" step (ci.yml) runs packages/tests/src/two-node side by side, a worker
 * per file. The files mostly wait on real timers, so one that has to wait for a worker adds its
 * whole time, a minute or more, to every pull request's build.
 */
const ROOT = resolve(import.meta.dir, '../../../..')

describe('the build job\'s two-node step', () => {
  it('has a worker for each two-node test file', () => {
    const files = readdirSync(join(ROOT, 'packages/tests/src/two-node')).filter(f => f.endsWith('.test.ts'))
    const step = readFileSync(join(ROOT, '.github/workflows/ci.yml'), 'utf8')
      .match(/^ +run: bun test packages\/tests\/src\/two-node --parallel=(\d+) /m)
    expect(step).not.toBeNull()
    expect(files.length).toBeGreaterThan(0)
    expect({ workers: Number(step![1]), files: files.length }).toEqual({ workers: Math.max(Number(step![1]), files.length), files: files.length })
  })
})
