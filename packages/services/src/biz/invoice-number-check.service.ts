import { config } from 'config'
import { mongoose } from 'db/connection'
import { homeScope } from 'db/home/home'
import { Invoice, Org } from 'db/models'
import { numberPartsOf } from 'db/plugins/invoice-number-parts'
import { logger } from '../logger/logger.js'
import { recordAuditEntry, systemActor } from './audit-log.service.js'
import { orgLocalParts } from './digest/digest-time.js'

/**
 * #994 (#929 §7.4): every night, on global and on every master, the stored running numbers are held against the
 * numbers themselves.
 *
 * Since #973 the next number of a series is read from each invoice's stored `numberHead` / `numberSeq`
 * (`invoice-numbering.service#currentMaxSuffix`, through the index `invoice_number_seq`), no longer from the numbers.
 * If a stored part drifts from its document (a raw writer that forgot `withNumberParts`, a hand edit, a bug), the
 * allocation hands out a wrong next number, and nothing else would notice. `scripts/reconcile-sequences.ts` is no
 * safety net: it is run by hand, skips the continuous series, and a master has no operator to run it.
 *
 * Per org, read only:
 * - **per head**: the highest stored `numberSeq` (read as the allocation reads it, a key per head through
 *   `invoice_number_seq`) against the highest running number read from the `invoiceNumber`s by `numberPartsOf`.
 *   That is the comparison made once on production after migration 0024;
 * - **drifted**: invoices whose stored `numberHead` / `numberSeq` differ from `numberPartsOf(invoiceNumber)`;
 * - **missing**: invoices whose number has a running number but that carry no `numberHead` (the allocation still
 *   reads those by the old scan, so they cost, but a head they belong to reads lower than its numbers).
 *
 * ⚠ It REPAIRS NOTHING: no invoice, no `Sequence`. A mismatch is a fault to understand first (which writer, since
 * when), and the repair is migration 0024's walk run again, by a person. It only reports:
 * - a log line at error level per org that does not match, with its heads, its counts and a few document ids;
 * - an audit row in that org under the system's name `invoice-number-check` (durable: logs go with a deploy, and a
 *   master's audit rows reach lgrai.app);
 * - {@link lastInvoiceNumberCheck}, which the sys-admin health (`/admin/nodes/health`) and a master's control socket
 *   status (`invoiceNumbers`) show beside the index report;
 * - the tick fails, so the scheduler's health counts it (`failures`, `lastError`).
 * A clean org leaves nothing but the night's one summary line.
 *
 * Cost: per org one streamed pass over its invoices (three fields, a batch at a time, never the whole org in memory)
 * and one aggregate over `invoice_number_seq` (a key per head). Nothing of it runs at an allocation.
 *
 * When: the first tick in the hour `INVOICE_NUMBER_CHECK_HOUR` (default 2) in Sofia, once a day per process, under
 * the scheduler's lease (`one`): before the backups and the shadow posting, outside a shop's hours.
 * `INVOICE_NUMBER_CHECK_INTERVAL_MS` is the tick (default 10 minutes; 0 turns it off, as the tests do).
 * Which orgs: those homed here (FR-20.85), the only place their numbers are allocated.
 */

/** The audit rows' system actor, and the scheduler's name. */
export const NUMBER_CHECK_ACTOR = 'invoice-number-check'

const SOFIA = 'Europe/Sofia'
/** Document ids a report names, at most, per org: enough to start looking. */
const EXAMPLES = 5

export interface HeadMismatch {
  head: string
  /** The highest stored `numberSeq` under this head, what the allocation reads; null when none is stored. */
  stored: number | null
  /** The highest running number read from the numbers whose head this is; null when none. */
  fromNumbers: number | null
}

export interface OrgNumberCheck {
  orgId: string
  invoices: number
  /** Heads compared: every head stored or read. */
  heads: number
  mismatchedHeads: HeadMismatch[]
  /** Invoices whose stored parts differ from `numberPartsOf(invoiceNumber)`. */
  drifted: number
  /** Invoices with a running number in their number but no stored `numberHead`. */
  missing: number
  /** A few ids of the drifted and missing invoices. */
  examples: string[]
}

export interface InvoiceNumberCheckReport {
  checkedAt: Date
  orgs: number
  invoices: number
  /** Only the orgs that do not match: a clean org is not listed. */
  mismatched: OrgNumberCheck[]
  /** Orgs the check could not read, with why. */
  failed: Array<{ orgId: string; error: string }>
}

export const isClean = (c: OrgNumberCheck): boolean => !c.mismatchedHeads.length && !c.drifted && !c.missing

type Parts = { _id: unknown; invoiceNumber?: unknown; numberHead?: unknown; numberSeq?: unknown }

/** One org's check. Reads only. */
export async function checkOrgInvoiceNumbers(orgId: string): Promise<OrgNumberCheck> {
  const oid = new mongoose.Types.ObjectId(String(orgId))
  const fromNumbers = new Map<string, number>()
  const out: OrgNumberCheck = { orgId: String(orgId), invoices: 0, heads: 0, mismatchedHeads: [], drifted: 0, missing: 0, examples: [] }
  const note = (id: unknown) => { if (out.examples.length < EXAMPLES) out.examples.push(String(id)) }

  // Every number of the org, a batch at a time: the parse is `numberPartsOf` itself, the one every writer uses.
  const cursor = Invoice.find({ orgId: oid }, { invoiceNumber: 1, numberHead: 1, numberSeq: 1 }).lean().cursor({ batchSize: 1000 })
  for await (const doc of cursor as unknown as AsyncIterable<Parts>) {
    out.invoices++
    const want = numberPartsOf(doc.invoiceNumber)
    if (want.numberSeq !== null) fromNumbers.set(want.numberHead, Math.max(fromNumbers.get(want.numberHead) ?? 0, want.numberSeq))
    if (typeof doc.numberHead !== 'string') {
      if (want.numberSeq !== null) {
        out.missing++
        note(doc._id)
      }
    } else if (doc.numberHead !== want.numberHead || (doc.numberSeq ?? null) !== want.numberSeq) {
      out.drifted++
      note(doc._id)
    }
  }

  // The stored maximum per head, read as the allocation reads it (`storedMax`): the top of each head in the index
  // `invoice_number_seq`, the one index whose order this sort is (no hint: a hint on an index still building fails).
  const rows: Array<{ _id: unknown; max: unknown }> = await Invoice.aggregate([
    { $match: { orgId: oid } },
    { $sort: { orgId: 1, numberHead: 1, numberSeq: -1 } },
    { $group: { _id: '$numberHead', max: { $first: '$numberSeq' } } },
  ]).exec()
  const stored = new Map<string, number>()
  for (const r of rows) if (typeof r._id === 'string' && r._id !== '' && typeof r.max === 'number') stored.set(r._id, r.max)

  const heads = new Set([...stored.keys(), ...fromNumbers.keys()])
  out.heads = heads.size
  for (const head of [...heads].sort()) {
    const s = stored.get(head) ?? null
    const n = fromNumbers.get(head) ?? null
    if (s !== n) out.mismatchedHeads.push({ head, stored: s, fromNumbers: n })
  }
  return out
}

let last: InvoiceNumberCheckReport | null = null

/** The last night's report in this process, or null before the first. */
export function lastInvoiceNumberCheck(): InvoiceNumberCheckReport | null {
  return last
}

/** The Sofia day this process last ran the check on. */
let ranOn: string | undefined

/** Tests only: forget the day this process last ran, and its report. */
export function forgetInvoiceNumberCheck(): void {
  ranOn = undefined
  last = null
}

const summaryOf = (c: OrgNumberCheck) => {
  const parts: string[] = []
  if (c.mismatchedHeads.length) parts.push(c.mismatchedHeads.map(h => `${h.head}: stored ${h.stored ?? 'none'}, numbers ${h.fromNumbers ?? 'none'}`).join('; '))
  if (c.drifted) parts.push(`${c.drifted} invoice(s) whose stored running number differs from their number`)
  if (c.missing) parts.push(`${c.missing} invoice(s) with a running number but no stored one`)
  return parts.join('; ')
}

/** Every org homed here, checked; the report kept for the health. Writes no invoice and no `Sequence`. */
export async function runInvoiceNumberCheck(now = new Date()): Promise<InvoiceNumberCheckReport> {
  const orgs = await Org.find({ ...(await homeScope('_id')) }).select('_id slug').lean<Array<{ _id: unknown; slug?: string }>>()
  const report: InvoiceNumberCheckReport = { checkedAt: now, orgs: orgs.length, invoices: 0, mismatched: [], failed: [] }
  for (const org of orgs) {
    const orgId = String(org._id)
    try {
      const c = await checkOrgInvoiceNumbers(orgId)
      report.invoices += c.invoices
      if (isClean(c)) continue
      report.mismatched.push(c)
      logger.error(
        { orgId, org: org.slug, mismatchedHeads: c.mismatchedHeads, drifted: c.drifted, missing: c.missing, examples: c.examples },
        'Invoice running numbers do not match the numbers (#994): the next number may be wrong. Nothing was repaired',
      )
      const audited = await recordAuditEntry({
        orgId, actor: systemActor(NUMBER_CHECK_ACTOR), action: 'mismatch', module: 'invoicing', entityType: 'invoice', entityId: orgId,
        entityName: `the nightly check: stored running numbers do not match the invoice numbers: ${summaryOf(c)}`.slice(0, 500),
        changes: [
          ...c.mismatchedHeads.map(h => ({ field: `numberSeq ${h.head}`, oldValue: h.fromNumbers, newValue: h.stored })),
          ...(c.drifted ? [{ field: 'drifted', oldValue: null, newValue: c.drifted }] : []),
          ...(c.missing ? [{ field: 'missing', oldValue: null, newValue: c.missing }] : []),
        ],
      })
      if (!audited) logger.warn({ orgId }, 'Invoice number check: its audit row was not written')
    } catch (e: any) {
      const error = String(e?.message ?? e).slice(0, 300)
      report.failed.push({ orgId, error })
      logger.error({ orgId, org: org.slug, error }, 'Invoice number check could not read the org')
    }
  }
  last = report
  logger.info({ orgs: report.orgs, invoices: report.invoices, mismatched: report.mismatched.length, failed: report.failed.length }, 'Invoice running numbers checked')
  return report
}

/**
 * One scheduler tick: in the configured hour, once a day, the check of every org homed here. A mismatch or an org it
 * could not read fails the tick once all have run, so the scheduler's health counts it.
 */
export async function invoiceNumberCheckTick(opts: { now?: Date; hour?: number } = {}): Promise<InvoiceNumberCheckReport | null> {
  const now = opts.now ?? new Date()
  const { date, hour } = orgLocalParts(now, SOFIA)
  if (hour !== (opts.hour ?? config.invoiceNumberCheck.hour) || ranOn === date) return null
  ranOn = date
  const report = await runInvoiceNumberCheck(now)
  const problems = [
    ...report.mismatched.map(c => `${c.orgId}: ${summaryOf(c)}`),
    ...report.failed.map(f => `${f.orgId} not read: ${f.error}`),
  ]
  if (problems.length) throw new Error(`Invoice running numbers: ${problems.join(' | ')}`.slice(0, 2000))
  return report
}
