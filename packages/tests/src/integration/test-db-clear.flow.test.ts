import { describe, it, expect, beforeAll, afterAll, afterEach } from 'bun:test'
import { Org } from 'db/models'
import { mongoose } from 'db/connection'
import { setupTestDB, teardownTestDB, clearCollections, testDbUri } from '../setup'
import { catalogChange, takeWritten } from '../written-collections'

/**
 * #1018: the test database between tests and between files.
 *
 * - `clearCollections()` empties the collections a document may have entered since the last clear,
 *   as `written-collections.ts` records them from the driver, and every collection whenever the
 *   record cannot vouch: after it, no document is left anywhere, as when every collection was emptied.
 * - A file's setup syncs the models' indexes, or finds them as the worker's previous file left them
 *   (its mark): either way each model has exactly its declared indexes.
 *
 * The order matters: the mark is only left by a file that changed no index, so those tests come
 * first, and `testDbUri()`, which stops the record vouching for the rest of the file, comes last.
 *
 * NOTE: no `.rejects` / `.resolves` (Bun-on-Windows deadlock, see Known Issues).
 */

beforeAll(async () => { await setupTestDB() }, 60_000)
afterAll(async () => {
  if (mongoose.models.ClearProbe) mongoose.deleteModel('ClearProbe')
  await teardownTestDB()
}, 60_000)
afterEach(async () => { await clearCollections() })

const db = () => mongoose.connection.db!

/** Every document left in the database, by collection: what the next test would meet. */
async function leftovers(): Promise<Record<string, number>> {
  const out: Record<string, number> = {}
  for (const { name } of await db().listCollections({}, { nameOnly: true }).toArray()) {
    if (name.startsWith('system.')) continue
    const n = await db().collection(name).countDocuments({})
    if (n) out[name] = n
  }
  return out
}

/** Each model with no collection, or with an index to drop or to create: what `syncIndexes()` would change. */
async function offModels(): Promise<string[]> {
  const present = new Set((await db().listCollections({}, { nameOnly: true }).toArray()).map(c => c.name))
  const off: string[] = []
  for (const model of Object.values(mongoose.connection.models)) {
    if (!present.has(model.collection.collectionName)) { off.push(`${model.modelName}: no collection`); continue }
    const { toDrop, toCreate } = await model.diffIndexes()
    if (toDrop.length || toCreate.length) off.push(`${model.modelName}: drop ${JSON.stringify(toDrop)}, create ${JSON.stringify(toCreate)}`)
  }
  return off
}

describe('a file starts with each model\'s collection and exactly its declared indexes', () => {
  it('after setup, synced or as the previous file left them', async () => {
    expect(Org.modelName).toBe('Org')
    expect(await offModels()).toEqual([])
  })
})

describe.if(Boolean(process.env.LGR_TEST_MONGO_URI))('the index mark, on the shared database', () => {
  const marks = () => new mongoose.mongo.MongoClient(process.env.LGR_TEST_MONGO_URI!)
  const markOf = async (name: string) => {
    const client = marks()
    try {
      return await client.db('lgr_test_marks').collection<{ _id: string }>('synced').findOne({ _id: name })
    } finally {
      await client.close()
    }
  }

  it('a file that changed no collection or index leaves the next one its mark, and the next setup takes it', async () => {
    const name = mongoose.connection.name
    expect(catalogChange()).toBeNull()
    await teardownTestDB()
    expect(await markOf(name)).toMatchObject({ models: expect.any(String) })
    await setupTestDB()
    expect(await markOf(name)).toBeNull()
    expect(await offModels()).toEqual([])
  })

  it('a file that changed an index leaves none, and the next setup syncs the index away', async () => {
    const name = mongoose.connection.name
    await Org.collection.createIndex({ clearProbe: 1 }, { name: 'clear_probe_1' })
    expect(catalogChange()).toContain('createIndex')
    await teardownTestDB()
    expect(await markOf(name)).toBeNull()
    await setupTestDB()
    expect((await Org.collection.indexes()).map(i => i.name)).not.toContain('clear_probe_1')
    expect(await offModels()).toEqual([])
    expect(catalogChange()).toBeNull()
  })
})

describe('what a clear empties', () => {
  let Probe: mongoose.Model<any>

  it('a model compiled after setup builds its collection and indexes, as Mongoose does by default', async () => {
    const schema = new mongoose.Schema({ key: String, n: Number }, { collection: 'clearprobes' })
    schema.index({ key: 1 }, { unique: true })
    Probe = mongoose.models.ClearProbe ?? mongoose.model('ClearProbe', schema)
    await Probe.init()
    expect((await db().collection('clearprobes').indexes()).map(i => i.name)).toContain('key_1')
    // Building them changed the catalog: this file leaves no mark.
    expect(catalogChange()).not.toBeNull()
  })

  it('records the collection of every way a document is written', async () => {
    const other = new mongoose.mongo.MongoClient((mongoose.connection as any)._connectionString)
    const cases: [string, string, () => Promise<unknown>][] = [
      ['Model.create', 'clearprobes', () => Probe.create({ key: 'a' })],
      ['doc.save() of a loaded document', 'clearprobes', async () => {
        const doc = await Probe.findOne({ key: 'a' })
        doc.n = 2
        await doc.save()
      }],
      ['updateOne with upsert', 'clearprobes', () => Probe.updateOne({ key: 'u' }, { $set: { n: 1 } }, { upsert: true })],
      ['findOneAndUpdate with upsert', 'clearprobes', () => Probe.findOneAndUpdate({ key: 'f' }, { $set: { n: 1 } }, { upsert: true })],
      ['insertMany', 'clearprobes', () => Probe.insertMany([{ key: 'm1' }, { key: 'm2' }])],
      ['bulkWrite', 'clearprobes', () => Probe.bulkWrite([
        { insertOne: { document: { key: 'b' } } },
        { replaceOne: { filter: { key: 'r' }, replacement: { key: 'r' }, upsert: true } },
      ])],
      ['Model.collection, raw', 'clearprobes', () => Probe.collection.insertOne({ key: 'raw' })],
      ['connection.db, a collection no model has', 'clear_scratch', () => db().collection('clear_scratch').insertOne({ x: 1 })],
      ['an insert command', 'clear_command', () => db().command({ insert: 'clear_command', documents: [{ x: 1 }] })],
      ['a bulk operation, when executed', 'clear_bulk', () => {
        const bulk = db().collection('clear_bulk').initializeUnorderedBulkOp()
        bulk.insert({ x: 1 })
        return bulk.execute()
      }],
      ['a transaction', 'clearprobes', async () => {
        const session = await mongoose.startSession()
        try {
          await session.withTransaction(async () => { await Probe.create([{ key: 't' }], { session }) })
        } finally {
          await session.endSession()
        }
      }],
      ['another client of the same database', 'clear_other', () => other.db(mongoose.connection.name).collection('clear_other').insertOne({ x: 1 })],
    ]
    try {
      for (const [label, collection, write] of cases) {
        takeWritten()
        await write()
        expect(`${label}: ${JSON.stringify(takeWritten())}`).toBe(`${label}: ${JSON.stringify({ names: [collection] })}`)
      }
    } finally {
      await other.close()
    }
    // takeWritten() took the record: empty them here, as the clear would have.
    for (const c of ['clearprobes', 'clear_scratch', 'clear_command', 'clear_bulk', 'clear_other']) await db().collection(c).deleteMany({})
    expect(await leftovers()).toEqual({})
  })

  it('after a clear no document is left anywhere', async () => {
    await Probe.create({ key: 'x' })
    await db().collection('clear_scratch').insertOne({ x: 1 })
    await Org.collection.insertOne({ name: 'clear probe org' })
    await clearCollections()
    expect(await leftovers()).toEqual({})
  })

  it('a write still on its way while a clear takes the record is in the next clear\'s', async () => {
    const pending = db().collection('clear_late').insertOne({ x: 1 })
    expect(takeWritten()).toEqual({ names: ['clear_late'] })
    await pending
    expect(takeWritten()).toEqual({ names: ['clear_late'] })
    await db().collection('clear_late').deleteMany({})
  })

  it('a deleting write is not recorded: it never leaves a document behind', async () => {
    await Probe.create({ key: 'd' })
    takeWritten()
    await Probe.deleteOne({ key: 'd' })
    await Probe.deleteMany({})
    await Probe.findOneAndDelete({ key: 'none' })
    expect(takeWritten()).toEqual({ names: [] })
  })

  it('$out, a rename or a command it does not know make the next clear empty every collection', async () => {
    await db().collection('clear_src').insertOne({ x: 1 })
    await db().collection('clear_src').aggregate([{ $match: {} }, { $out: 'clear_out' }]).toArray()
    expect(takeWritten()).toMatchObject({ untracked: expect.stringContaining('$out') })

    // dropTarget: a database a worker reuses from file to file may hold the target from an earlier run.
    await db().collection('clear_src').rename('clear_renamed', { dropTarget: true })
    expect(takeWritten()).toMatchObject({ untracked: expect.stringContaining('rename') })

    await db().admin().command({ fsync: 1 })
    expect(takeWritten()).toMatchObject({ untracked: expect.stringContaining('fsync') })

    // What those wrote is in collections the record never named (clear_renamed, and clear_out moved on
    // to clear_out_2): only a clear of every collection empties them.
    await db().collection('clear_out').rename('clear_out_2', { dropTarget: true })
    expect(await leftovers()).toMatchObject({ clear_renamed: 1, clear_out_2: 1 })
    await clearCollections()
    expect(await leftovers()).toEqual({})
  })

  it('once a child process is handed the database, every clear of the file empties every collection', async () => {
    expect(testDbUri()).toContain(mongoose.connection.name)
    await Probe.create({ key: 'c1' })
    expect(takeWritten()).toMatchObject({ untracked: expect.stringContaining('testDbUri') })
    await Probe.create({ key: 'c2' })
    expect(takeWritten()).toMatchObject({ untracked: expect.stringContaining('testDbUri') })
    expect(catalogChange()).not.toBeNull()
    await Probe.create({ key: 'c3' })
    await clearCollections()
    expect(await leftovers()).toEqual({})
  })
})
