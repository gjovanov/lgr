import { describe, it, expect } from 'bun:test'
import { TABLES, driverClasses, installWriteTracking } from '../written-collections'

/**
 * #1018: `clearCollections()` empties only the collections a document may have entered, as
 * `written-collections.ts` records them from the driver's methods. A method its tables do not
 * name is not watched: a driver upgrade that adds one must classify it here first, or documents
 * it writes would reach the next test.
 */

const methodsOf = (proto: object) =>
  Reflect.ownKeys(proto).filter(k => {
    const d = Object.getOwnPropertyDescriptor(proto, k)
    return k !== 'constructor' && typeof d?.value === 'function'
  })

describe('written-collections: every driver method is classified (#1018)', () => {
  const classes = driverClasses() as Record<keyof typeof TABLES, { prototype: object }>

  for (const [cls, table] of Object.entries(TABLES) as [keyof typeof TABLES, Record<string, string>][]) {
    it(`${cls}: each method of the prototype is in its table, and each entry is a method`, () => {
      const names = methodsOf(classes[cls].prototype)
      const symbols = names.filter(k => typeof k === 'symbol').map(String)
      const methods = names.filter((k): k is string => typeof k === 'string')
      // Only a client's `Symbol.asyncDispose`, which closes it, as `close` does.
      expect(symbols).toEqual(cls === 'MongoClient' ? ['Symbol(Symbol.asyncDispose)'] : [])
      expect(methods.filter(m => !(m in table)).sort()).toEqual([])
      expect(Object.keys(table).filter(m => !methods.includes(m)).sort()).toEqual([])
    })
  }

  it('wraps every method that is not `none`, once', () => {
    installWriteTracking()
    installWriteTracking()
    const tracked = Symbol.for('lgr.writeTracked')
    for (const [cls, table] of Object.entries(TABLES) as [keyof typeof TABLES, Record<string, string>][]) {
      const proto = classes[cls].prototype as Record<string, any>
      for (const [method, kind] of Object.entries(table)) {
        expect(`${cls}.${method} ${Boolean(proto[method][tracked])}`).toBe(`${cls}.${method} ${kind !== 'none'}`)
      }
    }
  })

  it('a delete is not a write: deleting never leaves a document a clear must empty', () => {
    for (const m of ['deleteOne', 'deleteMany', 'findOneAndDelete']) expect(TABLES.Collection[m]).toBe('none')
    for (const m of ['insertOne', 'insertMany', 'bulkWrite', 'updateOne', 'updateMany', 'replaceOne', 'findOneAndUpdate', 'findOneAndReplace']) {
      expect(TABLES.Collection[m]).toBe('adds')
    }
  })
})
