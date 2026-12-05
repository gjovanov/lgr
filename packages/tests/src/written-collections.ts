import { mongoose } from 'db/connection'

/**
 * Which collections of the test database a document may have entered since the last clear (#1018).
 *
 * Why: `clearCollections()` sent `listCollections` and a `deleteMany({})` to every collection (113)
 * after every test, where a typical test writes to ten or fifteen. In the median files that was a
 * third of every command the test process sent, and mongod spends ~40 % of the suite's CPU, so
 * each of those commands is paid for twice on a busy runner (measured 2026-12-05).
 *
 * Every write of the code under test ends in a method of the driver's `Collection`, `Db`, `Admin`,
 * `MongoClient` or `AggregationCursor`: Mongoose's own (`Model.create`, `doc.save()`), a raw
 * `Model.collection.insertOne`, `connection.db.collection(...)`, a migration's `db`, a second
 * client. Each method of those prototypes is classified below, and the ones that can add a
 * document, or create, drop or change a collection or an index, are wrapped to say so, when they
 * are called and again when they settle: a write still on its way while a clear runs is emptied
 * by the next clear, as it was when every collection was.
 * - `adds`: may put a document in its collection (an update may upsert): the collection is noted.
 * - `catalog`: creates, drops or changes a collection or an index, and adds no document.
 * - `command` / `pipeline`: decided by the command document, or by the stages (`$out`, `$merge`).
 * - `untracked`: may write to collections this cannot name (a rename's target, a client-wide bulk
 *   write): the next clear empties every collection.
 * - `none`: adds no document and changes nothing in the catalog (every read, every delete: a
 *   delete never makes a collection hold a document it did not hold).
 *
 * ⚠ `unit/written-collections.test.ts` fails on a method these tables do not name, so a driver
 * upgrade that adds one has to classify it. An unclassified method would write past the record,
 * and its documents would reach the next test.
 * ⚠ A child process writes past it too: hand one the database only through `testDbUri()`, which
 * stops the record vouching for the rest of the file.
 */

export type Kind = 'adds' | 'catalog' | 'command' | 'pipeline' | 'untracked' | 'none'

export const COLLECTION_METHODS: Record<string, Kind> = {
  insertOne: 'adds', insertMany: 'adds', bulkWrite: 'adds', updateOne: 'adds', updateMany: 'adds', replaceOne: 'adds',
  findOneAndUpdate: 'adds', findOneAndReplace: 'adds', initializeOrderedBulkOp: 'adds', initializeUnorderedBulkOp: 'adds',
  createIndex: 'catalog', createIndexes: 'catalog', dropIndex: 'catalog', dropIndexes: 'catalog', drop: 'catalog',
  createSearchIndex: 'catalog', createSearchIndexes: 'catalog', dropSearchIndex: 'catalog', updateSearchIndex: 'catalog',
  rename: 'untracked',
  aggregate: 'pipeline',
  find: 'none', findOne: 'none', count: 'none', countDocuments: 'none', estimatedDocumentCount: 'none', distinct: 'none',
  deleteOne: 'none', deleteMany: 'none', findOneAndDelete: 'none', watch: 'none', options: 'none', isCapped: 'none',
  indexes: 'none', indexExists: 'none', indexInformation: 'none', listIndexes: 'none', listSearchIndexes: 'none',
}

export const DB_METHODS: Record<string, Kind> = {
  command: 'command', runCursorCommand: 'command', aggregate: 'pipeline',
  createCollection: 'catalog', dropCollection: 'catalog', dropDatabase: 'catalog', createIndex: 'catalog',
  setProfilingLevel: 'catalog',
  renameCollection: 'untracked',
  admin: 'none', collection: 'none', collections: 'none', listCollections: 'none', indexInformation: 'none',
  profilingLevel: 'none', stats: 'none', watch: 'none', removeUser: 'none',
}

/** Commands sent to `admin`: the cross-database ones (a rename) run there. */
export const ADMIN_METHODS: Record<string, Kind> = {
  command: 'command',
  buildInfo: 'none', serverInfo: 'none', serverStatus: 'none', ping: 'none', listDatabases: 'none',
  replSetGetStatus: 'none', validateCollection: 'none', removeUser: 'none',
}

/** `Symbol.asyncDispose` is not listed: it closes the client, as `close` does. */
export const CLIENT_METHODS: Record<string, Kind> = {
  bulkWrite: 'untracked',
  connect: 'none', _connect: 'none', close: 'none', _close: 'none', asyncDispose: 'none', db: 'none',
  startSession: 'none', withSession: 'none', watch: 'none', appendMetadata: 'none', checkForNonGenuineHosts: 'none',
}

/** Stages added one by one: `out()` writes a whole collection, and so may a stage `addStage` is given. */
export const AGGREGATION_CURSOR_METHODS: Record<string, Kind> = {
  out: 'untracked', addStage: 'pipeline',
  clone: 'none', map: 'none', _initialize: 'none', explain: 'none', group: 'none', limit: 'none', match: 'none',
  project: 'none', lookup: 'none', redact: 'none', skip: 'none', sort: 'none', unwind: 'none', geoNear: 'none',
}

/** Commands, by lower-case name, that add no document and change no collection or index. */
const READ_COMMANDS = new Set([
  'find', 'getmore', 'killcursors', 'count', 'distinct', 'delete', 'listcollections', 'listindexes', 'listdatabases',
  'listsearchindexes', 'dbstats', 'collstats', 'datasize', 'dbhash', 'ping', 'hello', 'ismaster', 'buildinfo',
  'serverstatus', 'hostinfo', 'getparameter', 'getcmdlineopts', 'getlog', 'connectionstatus', 'explain', 'currentop',
  'top', 'validate', 'endsessions', 'replsetgetstatus', 'replsetgetconfig', 'usersinfo', 'rolesinfo',
])
/** Commands that change a collection, an index or a database setting, and add no document outside `system.*`. */
const CATALOG_COMMANDS = new Set([
  'create', 'drop', 'dropdatabase', 'createindexes', 'dropindexes', 'collmod', 'profile', 'compact', 'reindex',
  'createsearchindexes', 'dropsearchindex', 'updatesearchindex',
])

/** The database writes are recorded for. */
let database = ''
let written = new Set<string>()
/** Why the next clear must empty every collection, or null. */
let untracked: string | null = 'nothing recorded yet'
/** The same for every clear left in this file: a child process has the database (`stopVouching`). */
let handedOver: string | null = null
/** Why the catalog may differ from what the last index sync left, or null. */
let catalog: string | null = null

/** The database writes are recorded for, '' before `trackDatabase`. */
export function trackedDatabase(): string {
  return database
}

/** Name the database writes are recorded for, just emptied. */
export function trackDatabase(name: string): void {
  database = name
  written = new Set()
  untracked = null
}

/** The collections written since the last call, or why the record cannot vouch (then every collection must go). */
export function takeWritten(): { names: string[] } | { untracked: string } {
  const why = handedOver ?? untracked
  const names = [...written]
  written = new Set()
  untracked = null
  return why ? { untracked: why } : { names }
}

/**
 * Nothing is vouched for from now on, in this file: a child process was handed the database
 * (`testDbUri`), and what it writes, or does to an index, never passes through here.
 */
export function stopVouching(why: string): void {
  handedOver ??= why
}

/** Why the catalog may differ from what the last index sync left, or null. */
export function catalogChange(): string | null {
  return catalog ?? handedOver
}

/** The models' collections and indexes were just synced. */
export function forgetCatalogChanges(): void {
  catalog = null
}

function ours(db: unknown): boolean {
  return database !== '' && db === database
}

function noteUntracked(why: string): void {
  untracked ??= why
  catalog ??= why
}

function onPipeline(pipeline: unknown, where: string): void {
  if (!Array.isArray(pipeline)) return
  // Wherever it runs: `$out` and `$merge` may name another database's collection.
  if (pipeline.some(s => s && typeof s === 'object' && ('$out' in s || '$merge' in s))) noteUntracked(`${where}: $out/$merge`)
}

function onCommand(db: unknown, cmd: unknown, where: string): void {
  if (!cmd || typeof cmd !== 'object') return
  const name = Object.keys(cmd)[0]
  if (!name) return
  const key = name.toLowerCase()
  if (key === 'insert' || key === 'update' || key === 'findandmodify') {
    if (ours(db)) written.add(String((cmd as Record<string, unknown>)[name]))
    return
  }
  if (key === 'aggregate') return onPipeline((cmd as { pipeline?: unknown }).pipeline, where)
  if (READ_COMMANDS.has(key)) return
  if (CATALOG_COMMANDS.has(key)) {
    if (ours(db)) catalog ??= `${where} { ${name} }`
    return
  }
  // Anything else may write where this cannot see. Another database's command is not ours, but
  // `admin` runs the cross-database ones (renameCollection, applyOps, a client bulkWrite).
  if (ours(db) || db === 'admin') noteUntracked(`${where} { ${name} }`)
}

type Note = (self: any, args: any[]) => void

function noteFor(kind: Kind, method: string, where: string, dbOf: (self: any) => unknown, collOf: (self: any) => unknown): Note {
  switch (kind) {
    case 'adds': return self => { if (ours(dbOf(self))) written.add(String(collOf(self))) }
    case 'catalog': return self => { if (ours(dbOf(self))) catalog ??= where }
    case 'untracked': return () => noteUntracked(where)
    case 'pipeline': return (_, args) => onPipeline(method === 'addStage' ? [args[0]] : args[0], where)
    case 'command': return (self, args) => onCommand(dbOf(self), args[0], where)
    case 'none': return () => {}
  }
}

/** Note again once the call settles: a bulk operation writes when it is executed, a promise when it resolves. */
function afterwards(result: any, note: () => void, bulk: boolean): any {
  if (result && typeof result.then === 'function') {
    return result.then((v: unknown) => { note(); return v }, (e: unknown) => { note(); throw e })
  }
  if (bulk && result && typeof result.execute === 'function') {
    const execute = result.execute
    result.execute = function (this: unknown, ...args: unknown[]) {
      note()
      return afterwards(execute.apply(this, args), note, false)
    }
  }
  return result
}

const TRACKED = Symbol.for('lgr.writeTracked')

function wrap(proto: any, table: Record<string, Kind>, cls: string, dbOf: (self: any) => unknown, collOf: (self: any) => unknown): void {
  for (const [method, kind] of Object.entries(table)) {
    if (kind === 'none') continue
    const original = proto[method]
    if (typeof original !== 'function' || original[TRACKED]) continue
    const note = noteFor(kind, method, `${cls}.${method}`, dbOf, collOf)
    const bulk = method === 'initializeOrderedBulkOp' || method === 'initializeUnorderedBulkOp'
    const wrapped = function (this: unknown, ...args: unknown[]) {
      note(this, args)
      return afterwards(original.apply(this, args), () => note(this, args), bulk)
    }
    ;(wrapped as any)[TRACKED] = true
    proto[method] = wrapped
  }
}

/** The driver classes the tables describe: Mongoose's own driver, the one every client here uses. */
export function driverClasses() {
  const m = mongoose.mongo as any
  return { Collection: m.Collection, Db: m.Db, Admin: m.Admin, MongoClient: m.MongoClient, AggregationCursor: m.AggregationCursor }
}

export const TABLES = {
  Collection: COLLECTION_METHODS, Db: DB_METHODS, Admin: ADMIN_METHODS, MongoClient: CLIENT_METHODS,
  AggregationCursor: AGGREGATION_CURSOR_METHODS,
} as const

let installed = false

/** Wrap the driver's writing methods, once per module registry (each test file has its own under `--isolate`). */
export function installWriteTracking(): void {
  if (installed) return
  installed = true
  const { Collection, Db, Admin, MongoClient, AggregationCursor } = driverClasses()
  wrap(Collection.prototype, COLLECTION_METHODS, 'Collection', c => c.dbName, c => c.collectionName)
  wrap(Db.prototype, DB_METHODS, 'Db', d => d.databaseName, () => '')
  wrap(Admin.prototype, ADMIN_METHODS, 'Admin', () => 'admin', () => '')
  wrap(MongoClient.prototype, CLIENT_METHODS, 'MongoClient', () => 'admin', () => '')
  wrap(AggregationCursor.prototype, AGGREGATION_CURSOR_METHODS, 'AggregationCursor', () => '', () => '')
}
