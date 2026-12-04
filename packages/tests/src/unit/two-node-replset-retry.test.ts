import { describe, it, expect, spyOn, beforeEach, afterEach } from 'bun:test'
import type { MongoMemoryReplSet } from 'mongodb-memory-server'
import { againWhenPortTaken, startReplSet } from '../two-node/harness'
import { captureRejection } from '../helpers/capture-rejection'

/**
 * mongod can find the port that mongodb-memory-server chose for it taken (`startReplSet` in
 * two-node/harness.ts says how). The lane it happened in cannot make it happen on purpose, so the
 * second try is proved here, with the library's own error text from master run 42937803400.
 */
const taken = () => new Error('Port "33933" already in use')
const replSet = (name: string) => ({ name }) as unknown as MongoMemoryReplSet

describe('a replica set whose mongod found its port taken', () => {
  let warn: ReturnType<typeof spyOn>
  beforeEach(() => { warn = spyOn(console, 'warn').mockImplementation(() => {}) })
  afterEach(() => { warn.mockRestore() })

  it('is started again, and the one that came up is the one returned', async () => {
    const second = replSet('second')
    let calls = 0
    const got = await startReplSet(async () => { if (++calls === 1) throw taken(); return second })
    expect(got).toBe(second)
    expect(calls).toBe(2)
    // The log says it happened: how often it does is read from there.
    expect(warn.mock.calls.map(c => String(c[0]))).toEqual([
      '[two-node] mongod found its port taken: starting another replica set (try 2 of 3)',
    ])
  })

  it('is given up on after three tries, with the error of the last', async () => {
    const errors: Error[] = []
    const err = await captureRejection(startReplSet(async () => { errors.push(taken()); throw errors.at(-1) }))
    expect(errors).toHaveLength(3)
    expect(err).toBe(errors[2])
  })

  it('is not started again after any other failure', async () => {
    const other = new Error('Instance closed unexpectedly with code "14" and signal "null"')
    let calls = 0
    const err = await captureRejection(startReplSet(async () => { calls++; throw other }))
    expect(err).toBe(other)
    expect(calls).toBe(1)
    expect(warn.mock.calls).toHaveLength(0)
  })

  it('is started once when nothing is in its way', async () => {
    const only = replSet('only')
    let calls = 0
    expect(await startReplSet(async () => { calls++; return only })).toBe(only)
    expect(calls).toBe(1)
  })
})

/**
 * A node's port is chosen the same way, and bound only once the node has booted, seconds later:
 * the build job runs the two-node files side by side, each choosing ports while the others boot.
 * The text is what `startNode` throws when the node exited before it answered, with Bun's own words.
 */
describe('a node that found its port taken', () => {
  let warn: ReturnType<typeof spyOn>
  beforeEach(() => { warn = spyOn(console, 'warn').mockImplementation(() => {}) })
  afterEach(() => { warn.mockRestore() })
  const exited = () => new Error('global exited (1) before it answered:\nerror: Failed to start server. Is port 41234 in use?\n code: "EADDRINUSE"')

  it('is started again on another port', async () => {
    let calls = 0
    const got = await againWhenPortTaken(async () => { if (++calls === 1) throw exited(); return 'node' }, 'the global found its port taken: starting it again on another')
    expect(got).toBe('node')
    expect(calls).toBe(2)
    expect(warn.mock.calls.map(c => String(c[0]))).toEqual([
      '[two-node] the global found its port taken: starting it again on another (try 2 of 3)',
    ])
  })

  it('is not started again when it failed for any other reason', async () => {
    const other = new Error('global did not answer /api/health within 120 s:\nMongoServerSelectionError: connect ECONNREFUSED')
    let calls = 0
    const err = await captureRejection(againWhenPortTaken(async () => { calls++; throw other }, 'the global found its port taken'))
    expect(err).toBe(other)
    expect(calls).toBe(1)
  })
})
