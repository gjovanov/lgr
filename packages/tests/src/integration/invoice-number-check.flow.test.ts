import { describe, it, expect, beforeAll, afterAll, afterEach } from 'bun:test'
import { setupTestDB, teardownTestDB, clearCollections } from '../setup'
import { createTestContact, createTestInvoice, createTestOrg } from '../helpers/factories'
import { captureRejection } from '../helpers/capture-rejection'
import { config } from 'config'
import { forgetAllHomes } from 'db/home/home'
import { AuditLog, Invoice, Org, OrgHome, Sequence } from 'db/models'
import { getNextInvoiceNumber } from 'services/biz/invoice-numbering.service'
import {
  NUMBER_CHECK_ACTOR, checkOrgInvoiceNumbers, forgetInvoiceNumberCheck, invoiceNumberCheckTick, lastInvoiceNumberCheck,
  runInvoiceNumberCheck,
} from 'services/biz/invoice-number-check.service'

/**
 * #994 (#929 §7.4): the nightly check that every invoice's stored running number (`numberHead` / `numberSeq`, which
 * the next number is read from since #973) matches its number. A drifted `numberSeq` and a document without the
 * fields are reported, per head and by count; a clean org reports nothing; and nothing is written to an invoice or
 * a `Sequence`, on global and on a master.
 *
 * NOTE: no `.rejects` / `.resolves` (Bun-on-Windows deadlock, see Known Issues).
 */

const year = 2026
/** 02:30 in Sofia (UTC+2 in December): inside the check's hour. */
const NIGHT = new Date('2026-12-01T00:30:00.000Z')
const NOON = new Date('2026-12-01T10:00:00.000Z')

beforeAll(async () => { await setupTestDB() }, 60_000)
afterAll(async () => { await teardownTestDB() }, 60_000)
afterEach(async () => {
  await clearCollections()
  forgetInvoiceNumberCheck()
  forgetAllHomes()
  ;(config.node as any).role = 'global'
  ;(config.node as any).id = undefined
}, 30_000)

let n = 0
async function world() {
  const org = await createTestOrg({ slug: `number-check-994-${++n}` } as any)
  const orgId = String(org._id)
  const contact = await createTestContact(org._id)
  /** As every writer of this release stores one: through the model, its hooks deriving the parts. */
  const holds = (invoiceNumber: string) => createTestInvoice(org._id, contact._id, { invoiceNumber, status: 'sent' } as any)
  /** As a document a raw writer stored without the parts. */
  const rawWithoutParts = (invoiceNumber: string) => Invoice.collection.insertOne({
    orgId: org._id, invoiceNumber, type: 'invoice', direction: 'outgoing', status: 'sent', contactId: contact._id,
    issueDate: new Date(), dueDate: new Date(), currency: 'EUR', exchangeRate: 1, lines: [],
    billingAddress: { street: '-', city: '-', postalCode: '-', country: '-' },
  } as any)
  return { org, orgId, holds, rawWithoutParts }
}

/** A clean org: a yearly series, a continuous one, a draft and a till placeholder, each with the parts its number gives. */
async function cleanWorld() {
  const w = await world()
  for (let i = 1; i <= 5; i++) await w.holds(`INV-${year}-${String(i).padStart(7, '0')}`)
  await w.holds('CS-0000000012')
  await w.holds(`DRF-INV-${year}-00003`)
  await w.holds('~pending:abc')
  return w
}

/** Every invoice and every `Sequence` as stored, for "nothing was written". */
async function snapshot() {
  const [invoices, sequences] = await Promise.all([
    Invoice.collection.find({}).sort({ _id: 1 }).toArray(),
    Sequence.collection.find({}).sort({ _id: 1 }).toArray(),
  ])
  return JSON.stringify({ invoices, sequences })
}

const auditRows = () => AuditLog.find({ 'actor.name': NUMBER_CHECK_ACTOR }).lean()

describe('one org', () => {
  it('a clean org reports nothing', async () => {
    const w = await cleanWorld()
    const c = await checkOrgInvoiceNumbers(w.orgId)
    expect(c).toMatchObject({ invoices: 8, mismatchedHeads: [], drifted: 0, missing: 0, examples: [] })
    // INV-2026, CS, DRF-INV-2026; the placeholder has no running number and no head.
    expect(c.heads).toBe(3)

    const report = await runInvoiceNumberCheck(NIGHT)
    expect(report).toMatchObject({ orgs: 1, invoices: 8, mismatched: [], failed: [] })
    expect(await auditRows()).toEqual([])
  })

  it('a drifted numberSeq is reported, by head and as a drifted invoice', async () => {
    const w = await cleanWorld()
    const fifth = await Invoice.findOne({ orgId: w.org._id, invoiceNumber: `INV-${year}-0000005` }).lean()
    // A raw write, below the model's hooks: the stored running number no longer says what the number says.
    await Invoice.collection.updateOne({ _id: fifth!._id }, { $set: { numberSeq: 3 } })

    const c = await checkOrgInvoiceNumbers(w.orgId)
    expect(c.mismatchedHeads).toEqual([{ head: `INV-${year}`, stored: 4, fromNumbers: 5 }])
    expect(c).toMatchObject({ drifted: 1, missing: 0, examples: [String(fifth!._id)] })
  })

  it('a drifted numberHead is reported under both heads', async () => {
    const w = await cleanWorld()
    const cs = await Invoice.findOne({ orgId: w.org._id, invoiceNumber: 'CS-0000000012' }).lean()
    await Invoice.collection.updateOne({ _id: cs!._id }, { $set: { numberHead: 'CS-2026' } })

    const c = await checkOrgInvoiceNumbers(w.orgId)
    expect(c.mismatchedHeads).toEqual([
      { head: 'CS', stored: null, fromNumbers: 12 },
      { head: 'CS-2026', stored: 12, fromNumbers: null },
    ])
    expect(c.drifted).toBe(1)
  })

  it('an invoice with a running number but without the fields is reported as missing', async () => {
    const w = await cleanWorld()
    await w.rawWithoutParts(`INV-${year}-0000009`)
    // A placeholder without the fields has no running number: nothing to miss.
    await w.rawWithoutParts('~pending:raw')

    const c = await checkOrgInvoiceNumbers(w.orgId)
    expect(c.mismatchedHeads).toEqual([{ head: `INV-${year}`, stored: 5, fromNumbers: 9 }])
    expect(c).toMatchObject({ invoices: 10, drifted: 0, missing: 1 })
    expect(c.examples).toHaveLength(1)
  })
})

describe('the night', () => {
  it('reports only the org that does not match, and writes no invoice and no Sequence', async () => {
    const clean = await cleanWorld()
    const bad = await cleanWorld()
    // Both orgs have counters too: an allocation of each series the check must not touch.
    await getNextInvoiceNumber(clean.orgId, 'outgoing', 'invoice')
    await getNextInvoiceNumber(bad.orgId, 'outgoing', 'invoice')
    const top = await Invoice.findOne({ orgId: bad.org._id, invoiceNumber: `INV-${year}-0000005` }).lean()
    await Invoice.collection.updateOne({ _id: top!._id }, { $set: { numberSeq: 1 } })
    await bad.rawWithoutParts(`INV-${year}-0000007`)

    const before = await snapshot()
    const report = await runInvoiceNumberCheck(NIGHT)
    expect(await snapshot()).toBe(before)

    expect(report.orgs).toBe(2)
    expect(report.failed).toEqual([])
    expect(report.mismatched.map(c => c.orgId)).toEqual([bad.orgId])
    expect(report.mismatched[0]).toMatchObject({ drifted: 1, missing: 1, mismatchedHeads: [{ head: `INV-${year}`, stored: 4, fromNumbers: 7 }] })
    // Kept for the health (`/admin/nodes/health`, a master's `/status`).
    expect(lastInvoiceNumberCheck()?.mismatched.map(c => c.orgId)).toEqual([bad.orgId])

    // The mismatching org has its audit row under the system's name; the clean one none.
    const rows = await auditRows()
    expect(rows.map((r: any) => String(r.orgId))).toEqual([bad.orgId])
    expect(rows[0]).toMatchObject({ action: 'mismatch', module: 'invoicing', actor: { kind: 'system', name: NUMBER_CHECK_ACTOR } })
  })

  it('runs once, in its hour, and a mismatch fails the tick', async () => {
    const w = await cleanWorld()
    expect(await invoiceNumberCheckTick({ now: NOON, hour: 2 })).toBeNull()
    expect(lastInvoiceNumberCheck()).toBeNull()

    // A clean night passes.
    expect((await invoiceNumberCheckTick({ now: NIGHT, hour: 2 }))?.mismatched).toEqual([])
    // Once a day: the next tick of the same hour does nothing.
    const top = await Invoice.findOne({ orgId: w.org._id, invoiceNumber: `INV-${year}-0000005` }).lean()
    await Invoice.collection.updateOne({ _id: top!._id }, { $set: { numberSeq: 2 } })
    expect(await invoiceNumberCheckTick({ now: new Date(NIGHT.getTime() + 10 * 60_000), hour: 2 })).toBeNull()

    // The next night sees the drift and fails, so the scheduler's health counts it.
    const err = await captureRejection(invoiceNumberCheckTick({ now: new Date(NIGHT.getTime() + 24 * 3600_000), hour: 2 }))
    expect(err).toBeTruthy()
    expect(String(err.message)).toContain(`INV-${year}: stored 4, numbers 5`)
    expect(lastInvoiceNumberCheck()?.mismatched).toHaveLength(1)
  })
})

describe('on a master', () => {
  it('checks the orgs homed there, reports a mismatch and writes nothing', async () => {
    const mine = await cleanWorld()
    const other = await cleanWorld()
    await OrgHome.create({ orgId: mine.org._id, home: 'node-shop-1', epoch: 1 })
    await Org.updateOne({ _id: mine.org._id }, { $set: { homeEpochHighWater: 1 } }).exec()
    ;(config.node as any).role = 'master'
    ;(config.node as any).id = 'node-shop-1'
    forgetAllHomes()

    await mine.rawWithoutParts(`INV-${year}-0000008`)
    const top = await Invoice.findOne({ orgId: other.org._id, invoiceNumber: `INV-${year}-0000005` }).lean()
    await Invoice.collection.updateOne({ _id: top!._id }, { $set: { numberSeq: 1 } })

    const before = await snapshot()
    const report = await runInvoiceNumberCheck(NIGHT)
    expect(await snapshot()).toBe(before)

    // Only the org homed on this master; the other is another node's to check.
    expect(report.orgs).toBe(1)
    expect(report.mismatched.map(c => c.orgId)).toEqual([mine.orgId])
    expect(report.mismatched[0]).toMatchObject({ missing: 1, drifted: 0, mismatchedHeads: [{ head: `INV-${year}`, stored: 5, fromNumbers: 8 }] })
    expect((await auditRows()).map((r: any) => String(r.orgId))).toEqual([mine.orgId])
  })
})
