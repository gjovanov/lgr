import { describe, it, expect, beforeAll, afterAll, afterEach } from 'bun:test'
import { Elysia } from 'elysia'
import jwt from '@elysiajs/jwt'
import { setupTestDB, teardownTestDB, clearCollections } from '../setup'
import { createTestContact, createTestInvoice, createTestOrg, createTestUser } from '../helpers/factories'
import { createApiApp } from '../../../api/src/api.js'
import { spaErrorHandler } from '../../../api/src/spa-fallback.js'
import { config } from 'config'
import { Identity, Invoice, Sequence } from 'db/models'
import { sessionFor } from 'services/biz/auth.service'

/**
 * A sales document's two companion documents — „Декларация за съответствие" (CERT-…) and „Приемо-предавателен
 * протокол" (PPP-…) — are numbered once, by their first print, and every later print is the same document under the
 * same number (owner, 2026-12-03: "make sure reprinting doesn't duplicate these docs, but prints same copies").
 *
 * The invoices list links them by those numbers, and the Print dialog names them: both read what the document stores
 * (`certificateNumber`, `ppProtocolNumber`), and a print says the number in `x-document-number`, which the page names
 * the file by. Nothing but a first print gives a document a number: not an edit, not a new document's body (a copy),
 * not a conversion.
 *
 * Prints are asked for as Excel: the same route and the same numbering as the PDF, with no browser to launch.
 * NOTE: no `.rejects` / `.resolves` (Bun-on-Windows deadlock, see Known Issues).
 */

const signer = new Elysia().use(jwt({ name: 'jwt', secret: config.jwt.secret }))
const sign = (claims: object): Promise<string> => (signer as any).decorator.jwt.sign(claims)
const YEAR = new Date().getFullYear()

let app: Elysia
let passwordHash: string

beforeAll(async () => {
  await setupTestDB()
  passwordHash = await Bun.password.hash('test123')
  app = new Elysia().onError(spaErrorHandler({}) as any).use(createApiApp()) as any
}, 60_000)
afterAll(async () => { await teardownTestDB() }, 60_000)
afterEach(async () => { await clearCollections() }, 30_000)

/** A member linked to a person, and their session as sign-in issues it. */
async function member(org: any, role: string) {
  const email = `${role}-${Math.random().toString(36).slice(2, 8)}@companion.test`
  const identity = await Identity.create({ email, firstName: 'F', lastName: role, isActive: true, passwordSetBy: 'self', password: passwordHash } as any)
  const user = await createTestUser(org._id, { role, email, identityId: identity._id } as any)
  return { user, token: await sign(await sessionFor(user, identity)) }
}

async function world() {
  const org = await createTestOrg()
  const orgId = String(org._id)
  const contact = await createTestContact(org._id)
  const admin = await member(org, 'admin')

  async function call(method: string, path: string, body?: any, token: string = admin.token) {
    const res = await app.handle(new Request(`http://localhost/api/org/${orgId}${path}`, {
      method,
      headers: { authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    }))
    const type = res.headers.get('content-type') || ''
    return {
      status: res.status,
      number: res.headers.get('x-document-number'),
      json: type.includes('json') ? await res.json().catch(() => null) as any : null,
    }
  }
  /** A companion printed, as the Print dialog and the list's links ask for it. */
  const print = (id: string, kind: 'certificate' | 'ppprotocol', token: string = admin.token) =>
    call('GET', `/invoicing/export/${id}?format=xlsx&doc=${kind}&locale=bg`, undefined, token)
  const invoice = (overrides: Record<string, unknown> = {}) =>
    createTestInvoice(org._id, contact._id, { status: 'sent', ...overrides } as any)
  const stored = async (id: unknown) => {
    const doc = await Invoice.findById(id).lean().exec() as any
    return { certificate: doc?.certificateNumber ?? null, ppprotocol: doc?.ppProtocolNumber ?? null }
  }
  /** How many numbers a companion's series has drawn this year. */
  const drawn = async (kind: 'certificate' | 'ppprotocol') =>
    ((await Sequence.findOne({ orgId, prefix: kind === 'certificate' ? 'CERTIFICATE' : 'PP_PROTOCOL', year: YEAR }).lean().exec()) as any)?.lastNumber ?? 0

  return { org, orgId, contact, admin, call, print, invoice, stored, drawn }
}

const cert = (n: number) => `CERT-${YEAR}-${String(n).padStart(5, '0')}`
const ppp = (n: number) => `PPP-${YEAR}-${String(n).padStart(5, '0')}`

describe('a companion document keeps the number its first print gave it', () => {
  it('the first print numbers it, says the number, and stores it on the document', async () => {
    const w = await world()
    const inv = await w.invoice()
    expect(await w.stored(inv._id)).toEqual({ certificate: null, ppprotocol: null })

    const c = await w.print(String(inv._id), 'certificate')
    const p = await w.print(String(inv._id), 'ppprotocol')

    expect([c.status, c.number]).toEqual([200, cert(1)])
    expect([p.status, p.number]).toEqual([200, ppp(1)])
    expect(await w.stored(inv._id)).toEqual({ certificate: cert(1), ppprotocol: ppp(1) })
  }, 60_000)

  it('a reprint is the same document: the same number, and nothing drawn from either series', async () => {
    const w = await world()
    const inv = await w.invoice()
    await w.print(String(inv._id), 'certificate')
    await w.print(String(inv._id), 'ppprotocol')
    expect([await w.drawn('certificate'), await w.drawn('ppprotocol')]).toEqual([1, 1])

    for (let i = 0; i < 3; i++) {
      const c = await w.print(String(inv._id), 'certificate')
      const p = await w.print(String(inv._id), 'ppprotocol')
      expect([c.status, c.number, p.status, p.number]).toEqual([200, cert(1), 200, ppp(1)])
    }

    expect([await w.drawn('certificate'), await w.drawn('ppprotocol')]).toEqual([1, 1])
    expect(await w.stored(inv._id)).toEqual({ certificate: cert(1), ppprotocol: ppp(1) })
  }, 60_000)

  it('each document has its own: the next one draws the next number, and the first keeps its own', async () => {
    const w = await world()
    const first = await w.invoice()
    const second = await w.invoice()

    expect((await w.print(String(first._id), 'certificate')).number).toBe(cert(1))
    expect((await w.print(String(second._id), 'certificate')).number).toBe(cert(2))
    expect((await w.print(String(first._id), 'certificate')).number).toBe(cert(1))

    expect((await w.stored(first._id)).certificate).toBe(cert(1))
    expect((await w.stored(second._id)).certificate).toBe(cert(2))
  }, 60_000)

  it('two first prints at once settle on one number, and both answer it', async () => {
    const w = await world()
    const inv = await w.invoice()

    const [a, b] = await Promise.all([w.print(String(inv._id), 'certificate'), w.print(String(inv._id), 'certificate')])

    expect([a.status, b.status]).toEqual([200, 200])
    const kept = (await w.stored(inv._id)).certificate
    expect(kept).toMatch(new RegExp(`^CERT-${YEAR}-0000[12]$`))
    expect([a.number, b.number]).toEqual([kept, kept])
    // Never a second number on the document: a reprint now answers the one it kept.
    expect((await w.print(String(inv._id), 'certificate')).number).toBe(kept)
  }, 60_000)

  it('a read-only role reprints a number that exists, and never draws one', async () => {
    const w = await world()
    const auditor = await member(w.org, 'nra_auditor')
    const numbered = await w.invoice()
    await w.print(String(numbered._id), 'certificate')
    const fresh = await w.invoice()

    const again = await w.print(String(numbered._id), 'certificate', auditor.token)
    expect([again.status, again.number]).toEqual([200, cert(1)])

    const refused = await w.print(String(fresh._id), 'certificate', auditor.token)
    expect(refused.status).toBe(403)
    expect((await w.stored(fresh._id)).certificate).toBeNull()
    expect(await w.drawn('certificate')).toBe(1)
  }, 60_000)
})

describe('nothing but a first print gives a document a companion number', () => {
  it('an edit keeps the numbers, whatever its body says about them', async () => {
    const w = await world()
    const inv = await w.invoice()
    await w.print(String(inv._id), 'certificate')
    await w.print(String(inv._id), 'ppprotocol')

    // The form saves the document whole; a stale or a hostile body names other numbers, or none.
    const res = await w.call('PUT', `/invoices/${inv._id}`, { notes: 'edited after the companions were printed', certificateNumber: 'CERT-HAND-1', ppProtocolNumber: '' })

    expect(res.status).toBe(200)
    expect(await w.stored(inv._id)).toEqual({ certificate: cert(1), ppprotocol: ppp(1) })
    expect((await Invoice.findById(inv._id).lean().exec() as any).notes).toBe('edited after the companions were printed')
  }, 60_000)

  it('a new document starts without one, even when its body names one (a copy of a printed document)', async () => {
    const w = await world()
    const res = await w.call('POST', '/invoices', {
      type: 'invoice', direction: 'outgoing', contactId: String(w.contact._id), issueDate: new Date().toISOString().slice(0, 10), currency: 'EUR',
      lines: [{ description: 'Service', quantity: 1, unit: 'pcs', unitPrice: 10, taxRate: 20 }],
      subtotal: 10, taxTotal: 2, total: 12,
      certificateNumber: cert(7), ppProtocolNumber: ppp(7),
    })

    expect(res.status).toBe(200)
    const id = res.json.invoice?._id || res.json.invoice?.id
    expect(await w.stored(id)).toEqual({ certificate: null, ppprotocol: null })
    // Its first print draws from the series, which nothing advanced.
    expect((await w.print(String(id), 'certificate')).number).toBe(cert(1))
  }, 60_000)

  it('an invoice made from a printed proforma gets numbers of its own, never the proforma\'s', async () => {
    const w = await world()
    const proforma = await w.invoice({ type: 'proforma', invoiceNumber: `PRF-${Date.now()}` })
    expect((await w.print(String(proforma._id), 'certificate')).number).toBe(cert(1))

    const converted = await w.call('POST', `/invoices/${proforma._id}/convert`, {})
    expect(converted.status).toBe(200)
    const invoiceId = converted.json.invoice?._id || converted.json.invoice?.id
    expect(invoiceId).toBeTruthy()

    expect(await w.stored(invoiceId)).toEqual({ certificate: null, ppprotocol: null })
    expect((await w.print(String(invoiceId), 'certificate')).number).toBe(cert(2))
    expect((await w.stored(proforma._id)).certificate).toBe(cert(1))
  }, 60_000)
})

describe('the invoices list', () => {
  it('a row carries the numbers its „Свързани документи" cell links, and a row never printed carries none', async () => {
    const w = await world()
    const printed = await w.invoice()
    await w.print(String(printed._id), 'certificate')
    await w.print(String(printed._id), 'ppprotocol')
    const plain = await w.invoice()

    // As the list asks: rows, not documents (FR-30.7).
    const res = await w.call('GET', '/invoices?fields=list&direction=outgoing&types=invoice,credit_note,debit_note&size=50')

    expect(res.status).toBe(200)
    const rows = (res.json.invoices ?? res.json.items ?? []) as any[]
    const row = (id: unknown) => rows.find(r => String(r._id ?? r.id) === String(id))
    expect([row(printed._id)?.certificateNumber, row(printed._id)?.ppProtocolNumber]).toEqual([cert(1), ppp(1)])
    expect([row(plain._id)?.certificateNumber ?? null, row(plain._id)?.ppProtocolNumber ?? null]).toEqual([null, null])
    // Listing them drew nothing.
    expect([await w.drawn('certificate'), await w.drawn('ppprotocol')]).toEqual([1, 1])
  }, 60_000)
})
