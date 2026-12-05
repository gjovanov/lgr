import { setDefaultTimeout } from 'bun:test'
import { createHash } from 'node:crypto'
// Loaded only where a file starts its own (no shared replica set): ~75 ms a file otherwise (#1018).
import type { MongoMemoryReplSet } from 'mongodb-memory-server'
import { mongoose } from 'db/connection'
import { initServiceContext } from 'services/context'
import {
  catalogChange, forgetCatalogChanges, installWriteTracking, stopVouching, takeWritten, trackDatabase, trackedDatabase,
} from './written-collections'

installWriteTracking()

/**
 * A replica set that outlives the test files, started by `with-test-mongo.ts` (CI). Unset, each
 * file starts and stops its own, as it always did.
 *
 * ⚠ Why: per file, starting a replica set took ~0.9 s, `syncIndexes()` on its empty database
 * ~1.0 s, and stopping it ~0.3 s, against a few hundred milliseconds of tests in a typical file
 * (measured on the CI runner's shape, 2026-10-30). With the shared one, a test process keeps ONE
 * database from file to file and empties it at the start of each, so its indexes stay and
 * `syncIndexes()` only checks them: ~0.2 s a file.
 */
const SHARED_URI = process.env.LGR_TEST_MONGO_URI || ''

/**
 * #490: the same per-test limit `bun run test` passes (`--timeout 120000`), for a file run on its own.
 * Without it Bun's 5 s applies, and a test that waits out a 30 s idempotency window (`WAIT_MS`) is cut
 * off mid-request: its `afterEach` then hangs on the request still holding the device, the in-memory
 * mongod is reaped ("killed N dangling processes"), and every later test in the file reads as a broken
 * database. ⚠ `bunfig.toml`'s `[test] timeout` is not read by Bun, so it is set here.
 */
setDefaultTimeout(120_000)

let mongod: MongoMemoryReplSet | null = null
let refCount = 0
let connectingPromise: Promise<void> | null = null

/** `uri` with `db` as its database, its options kept (`?replicaSet=…`). Not `URL`: it refuses a host list. */
function withDatabase(uri: string, db: string): string {
  const m = /^(mongodb(?:\+srv)?:\/\/[^/?]+)(?:\/[^?]*)?(\?.*)?$/.exec(uri)
  if (!m) throw new Error(`LGR_TEST_MONGO_URI is not a MongoDB URI: ${uri}`)
  return `${m[1]}/${db}${m[2] ?? ''}`
}

/**
 * #1018: what each file's start spent on indexes. Mongoose built every model's collection and
 * indexes on connect (`autoCreate`, `autoIndex`), and `syncIndexes()` then checked them all again:
 * about 520 commands a file, against a database whose indexes the worker's previous file had left
 * exactly as declared. So the connection builds nothing, `syncModels()` does it once, and a file
 * that changed no collection or index tells the next file of its worker that it need not (`MARKS`).
 * Once synced, Mongoose's defaults are back (`buildLaterModels`): a model a test compiles later
 * builds its collection and indexes as it always did.
 */
const CONNECT = { autoIndex: false, autoCreate: false }

/**
 * Where a file leaves its mark: `{ _id: <its database>, models }` in a database of its own, so the
 * test database holds nothing the tests did not put there. `models` fingerprints the models'
 * collections and declared indexes: a file that loads other models, or other indexes, syncs.
 */
const MARKS = { db: 'lgr_test_marks', collection: 'synced' }
type Mark = { _id: string; models?: string }
/** The fingerprint of the models this file's setup found synced, or synced itself (shared database only). */
let syncedModels = ''

const debug = (line: string) => { if (process.env.LGR_TEST_CLEAR_DEBUG) console.warn(`[test-db] ${line}`) }

const models = () => Object.values(mongoose.connection.models)

function modelsFingerprint(): string {
  const described = models()
    .map(m => {
      const { collation, capped, timeseries, clusteredIndex, collectionOptions } = m.schema.options as Record<string, unknown>
      return [m.modelName, m.collection.collectionName, m.schema.indexes(), { collation, capped, timeseries, clusteredIndex, collectionOptions }]
    })
    .sort((a, b) => String(a[0]).localeCompare(String(b[0])))
  return createHash('sha256').update(JSON.stringify(described)).digest('hex')
}

/**
 * Every model's collection and declared indexes, as `mongoose.syncIndexes()` makes them, an index
 * no model declares dropped. Collections in parallel (its loop awaited the 113 models one by one:
 * 4.2 s on an empty database), the models of one collection in turn. The collection first, as its
 * `autoCreate` does, so that a model with no index of its own still has one.
 */
async function syncModels(): Promise<void> {
  const byCollection = new Map<string, ReturnType<typeof models>>()
  for (const model of models()) {
    const name = model.collection.collectionName
    byCollection.set(name, [...(byCollection.get(name) ?? []), model])
  }
  await Promise.all([...byCollection.values()].map(async group => {
    await group[0].createCollection()
    for (const model of group) await model.syncIndexes()
  }))
}

/** Mongoose's defaults again, for the models a test compiles after setup. */
function buildLaterModels(): void {
  delete mongoose.connection.config.autoIndex
  delete mongoose.connection.config.autoCreate
}

export async function setupTestDB() {
  refCount++
  // If already connecting, wait for it
  if (connectingPromise) {
    await connectingPromise
    return
  }
  if (mongoose.connection.readyState === 1) {
    return
  }
  // First caller creates the connection.
  // Replica set required so code using mongoose.startSession() + session.withTransaction()
  // works in tests the same way it works against the containerised replset.
  connectingPromise = (async () => {
    // Every model before the fingerprint and the sync, whatever the file imported: dal-mongo loads `db/models`.
    const { createMongoRepositories } = await import('dal-mongo')
    if (SHARED_URI) {
      // One database per test process: the process runs one file at a time (Bun's --parallel runs
      // files in several processes), so whatever is in it was left by the previous file.
      const name = `lgr_test_${process.pid}`
      await mongoose.connect(withDatabase(SHARED_URI, name), CONNECT)
      // Recorded from here: a write that lands after the clear below is in the first clear's record.
      trackDatabase(name)
      // Taken, never only read: a file that dies before its teardown leaves no mark, and the next syncs.
      const mark = await mongoose.connection.getClient().db(MARKS.db).collection<Mark>(MARKS.collection)
        .findOneAndDelete({ _id: name })
      const present = new Set(await clearEverything(mongoose.connection.db!))
      // The models as they are now: one a test compiles later is not synced here, so it is not in the mark.
      syncedModels = modelsFingerprint()
      const missing = models().find(m => !present.has(m.collection.collectionName))
      if (mark?.models === syncedModels && !missing) {
        debug(`${name}: indexes as the previous file left them`)
      } else {
        debug(`${name}: syncing (${!mark ? 'no mark' : mark.models !== syncedModels ? 'other models' : `no ${missing!.collection.collectionName}`})`)
        await syncModels()
      }
    } else {
      const { MongoMemoryReplSet } = await import('mongodb-memory-server')
      mongod = await MongoMemoryReplSet.create({ replSet: { count: 1 } })
      await mongoose.connect(mongod.getUri(), CONNECT)
      trackDatabase(mongoose.connection.name)
      await syncModels()
    }
    buildLaterModels()
    // The indexes are the models' now: what changes them from here on is this file's doing.
    forgetCatalogChanges()
    // Initialize service context with Mongo-backed DAL repos
    const repos = await createMongoRepositories({ backend: 'mongo' })
    initServiceContext(repos)
  })()
  await connectingPromise
}

/** The running test database's URI, for a child process that has to use the same one. */
export function testDbUri(): string {
  // What the child writes, and any index it changes, never passes through this process (#1018).
  stopVouching('testDbUri(): a child process has the database')
  if (SHARED_URI) return withDatabase(SHARED_URI, mongoose.connection.name)
  if (!mongod) throw new Error('testDbUri() before setupTestDB()')
  return mongod.getUri(mongoose.connection.name)
}

export async function teardownTestDB() {
  refCount--
  if (refCount > 0) return
  connectingPromise = null
  if (SHARED_URI) await leaveMark()
  await mongoose.disconnect()
  if (mongod) {
    await mongod.stop()
    mongod = null
  }
}

/**
 * For the next file of this worker: the models' indexes are as `syncModels()` left them, unless
 * this file changed a collection or an index itself, or handed the database to a child process.
 * Only an optimisation: a mark that cannot be written means the next file syncs.
 */
async function leaveMark(): Promise<void> {
  const name = mongoose.connection.name
  const changed = catalogChange()
  if (changed !== null) debug(`${name}: no mark (${changed})`)
  if (mongoose.connection.readyState !== 1 || changed !== null || !syncedModels) return
  if (name !== `lgr_test_${process.pid}`) return
  await mongoose.connection.getClient().db(MARKS.db).collection<Mark>(MARKS.collection)
    .updateOne({ _id: name }, { $set: { models: syncedModels } }, { upsert: true })
    .catch(() => {})
}

/**
 * Empty the collections written since the last clear (`written-collections.ts`, #1018): after it the
 * database holds no document, as it did when every collection was emptied. Every collection is,
 * still, whenever the record cannot vouch for what was written: a child process had the database,
 * or something ran that may write where the record cannot see.
 */
export async function clearCollections() {
  const db = mongoose.connection.db
  if (!db) return
  const written = takeWritten()
  if ('untracked' in written || db.databaseName !== trackedDatabase()) {
    debug(`clearCollections: every collection (${'untracked' in written ? written.untracked : 'another database'})`)
    await clearEverything(db)
    return
  }
  await emptyCollections(db, written.names)
}

type Db = NonNullable<typeof mongoose.connection.db>

/** Empty every collection of `db`, and answer their names. */
async function clearEverything(db: Db): Promise<string[]> {
  const names = (await db.listCollections({}, { nameOnly: true }).toArray()).map(c => c.name)
  await emptyCollections(db, names)
  return names
}

/**
 * Four deletes at a time, never all at once (#1021): right after a connect the pool is empty, and 113
 * deletes at once made it open ~16 connections, two at a time, which took longer than the deletes.
 */
async function emptyCollections(db: Db, names: string[]): Promise<void> {
  // system.* (a view's definition, say) refuses a plain delete.
  const queue = names.filter(n => !n.startsWith('system.'))
  const lane = async () => { for (let n = queue.shift(); n !== undefined; n = queue.shift()) await db.collection(n).deleteMany({}) }
  await Promise.all([lane(), lane(), lane(), lane()])
}
