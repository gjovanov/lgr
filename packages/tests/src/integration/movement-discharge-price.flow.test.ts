import { describe, it, expect, beforeAll, afterAll, afterEach } from 'bun:test'
import { Elysia } from 'elysia'
import jwt from '@elysiajs/jwt'
import { setupTestDB, teardownTestDB, clearCollections } from '../setup'
import { createTestOrg, createTestProduct, createTestUser, createTestWarehouse } from '../helpers/factories'
import { createApiApp } from '../../../api/src/api.js'
import { spaErrorHandler } from '../../../api/src/spa-fallback.js'
import { config } from 'config'
import { Identity, StockLevel, StockMovement } from 'db/models'
import { sessionFor } from 'services/biz/auth.service'

/**
 * „Цена на изписване" (owner, 2026-12-03): on a dispatch or a transfer, the tag icon before a line's Unit Cost lists the
 * article's prices, as an invoice line's „Избор на цена" does, and the one picked becomes the line's unit cost.
 *
 * What the page reads and writes, through the routes it calls:
 *   - the menu: `GET /pricing/options?all=true` (every named price: the selling price, „Цена на едро", the filterless
 *     „Цена N" slots), after the average cost and the purchase price the page reads itself (`MovementCostField`);
 *   - the line: the picked figure is its `unitCost`, kept as the movement's price;
 *   - and what it does NOT change: the goods are valued at the source's own cost — a dispatch never moves an average,
 *     and a transfer between two of our own warehouses arrives at what the goods cost where they left (#778). So a
 *     selling price picked as the discharge price prices the document, never the stock.
 *
 * NOTE: no `.rejects` / `.resolves` (Bun-on-Windows deadlock, see Known Issues).
 */

const signer = new Elysia().use(jwt({ name: 'jwt', secret: config.jwt.secret }))
const sign = (claims: object): Promise<string> => (signer as any).decorator.jwt.sign(claims)

let app: Elysia
let passwordHash: string

beforeAll(async () => {
  await setupTestDB()
  passwordHash = await Bun.password.hash('test123')
  app = new Elysia().onError(spaErrorHandler({}) as any).use(createApiApp()) as any
}, 60_000)
afterAll(async () => { await teardownTestDB() }, 60_000)
afterEach(async () => { await clearCollections() }, 30_000)

async function member(org: any, role: string) {
  const email = `${role}-${Math.random().toString(36).slice(2, 8)}@discharge.test`
  const identity = await Identity.create({ email, firstName: 'F', lastName: role, isActive: true, passwordSetBy: 'self', password: passwordHash } as any)
  const user = await createTestUser(org._id, { role, email, identityId: identity._id } as any)
  return { user, token: await sign(await sessionFor(user, identity)) }
}

async function world() {
  const org = await createTestOrg()
  const orgId = String(org._id)
  const main = await createTestWarehouse(org._id, { name: 'Main', code: 'MAIN', isDefault: true } as any)
  const shop = await createTestWarehouse(org._id, { name: 'Shop', code: 'SHOP' } as any)
  // Bought at 2.50, sold at 4.00, and two named prices: a wholesale slot and a filterless „Цена 3".
  const bolt = await createTestProduct(org._id, {
    sku: 'DP-0001', name: 'Bolt M8', purchasePrice: 2.5, sellingPrice: 4,
    priceTiers: [
      { name: 'Цена на едро', percent: 28, finalPrice: 3.2, manualOverride: false },
      { name: 'Цена 3', percent: 40, finalPrice: 3.5, manualOverride: false },
    ],
  } as any)
  const admin = await member(org, 'admin')

  async function call(method: string, path: string, body?: any, token: string = admin.token) {
    const res = await app.handle(new Request(`http://localhost/api/org/${orgId}${path}`, {
      method,
      headers: { authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'content-type': 'application/json' }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    }))
    return { status: res.status, json: await res.json().catch(() => null) as any }
  }
  const idOf = (res: any): string => res.json.stockMovement._id || res.json.stockMovement.id
  /** A movement of the bolt, made and confirmed through the routes, as the form saves it. */
  async function booked(type: string, sides: Record<string, unknown>, quantity: number, unitCost: number, token: string = admin.token) {
    const made = await call('POST', '/warehouse/movement', {
      type, date: new Date().toISOString().slice(0, 10), ...sides,
      lines: [{ productId: String(bolt._id), quantity, unitCost, totalCost: quantity * unitCost }], totalAmount: quantity * unitCost,
    }, token)
    expect([made.status, made.json?.code]).toEqual([200, undefined])
    const confirmed = await call('POST', `/warehouse/movement/${idOf(made)}/confirm`, {}, token)
    expect([confirmed.status, confirmed.json?.code]).toEqual([200, undefined])
    return idOf(made)
  }
  const level = (warehouse: any) => StockLevel.findOne({ orgId, productId: bolt._id, warehouseId: warehouse._id }).lean().exec() as Promise<any>
  const line = async (id: string) => ((await StockMovement.findById(id).lean().exec()) as any).lines[0]
  /** The menu's half from the server: what the tag icon lists after the page's own cost figures. */
  const options = async (token: string = admin.token) => call('GET', `/pricing/options?productId=${bolt._id}&quantity=1&all=true`, undefined, token)

  return { org, orgId, main, shop, bolt, admin, call, booked, level, line, options }
}

describe('the discharge-price menu', () => {
  it('lists the selling price and every named price of the article, filterless slots included', async () => {
    const w = await world()
    const res = await w.options()
    expect(res.status).toBe(200)
    const listed = (res.json.options as any[]).map(o => [o.type, o.name, o.price])
    expect(listed).toEqual([
      ['base', 'Selling price', 4],
      ['tier', 'Цена на едро', 3.2],
      ['tier', 'Цена 3', 3.5],
    ])
  }, 60_000)

  it('is open to the role that works the warehouse, as to the admin', async () => {
    const w = await world()
    const keeper = await member(w.org, 'warehouse_manager')
    const res = await w.options(keeper.token)
    expect(res.status).toBe(200)
    expect((res.json.options as any[]).map(o => o.price)).toEqual([4, 3.2, 3.5])
  }, 60_000)
})

describe('a picked discharge price prices the movement, never the stock', () => {
  it('a transfer between our own warehouses keeps the picked price on its line, and the goods arrive at their cost', async () => {
    const w = await world()
    await w.booked('receipt', { toWarehouseId: String(w.main._id) }, 10, 2.5)

    // „Цена на едро" picked on the transfer's line.
    const id = await w.booked('transfer', { fromWarehouseId: String(w.main._id), toWarehouseId: String(w.shop._id) }, 4, 3.2)

    const l = await w.line(id)
    expect([l.unitCost, l.totalCost, l.resolvedUnitCost]).toEqual([3.2, 12.8, 2.5])
    const [there, here] = [await w.level(w.shop), await w.level(w.main)]
    expect([there.quantity, there.avgCost]).toEqual([4, 2.5])
    expect([here.quantity, here.avgCost]).toEqual([6, 2.5])
  }, 60_000)

  it('a dispatch keeps the picked price on its line and moves no average', async () => {
    const w = await world()
    await w.booked('receipt', { toWarehouseId: String(w.main._id) }, 10, 2.5)

    // The selling price picked on the dispatch's line.
    const id = await w.booked('dispatch', { fromWarehouseId: String(w.main._id) }, 3, 4)

    const l = await w.line(id)
    expect([l.unitCost, l.totalCost, l.resolvedUnitCost]).toEqual([4, 12, 2.5])
    const here = await w.level(w.main)
    expect([here.quantity, here.avgCost]).toEqual([7, 2.5])
  }, 60_000)

  it('a draft keeps the picked price through a save and a reload, as the form sends it', async () => {
    const w = await world()
    const made = await w.call('POST', '/warehouse/movement', {
      type: 'dispatch', date: new Date().toISOString().slice(0, 10), fromWarehouseId: String(w.main._id),
      lines: [{ productId: String(w.bolt._id), quantity: 2, unitCost: 2.5, totalCost: 5 }], totalAmount: 5,
    })
    expect(made.status).toBe(200)
    const id = made.json.stockMovement._id || made.json.stockMovement.id

    // Re-priced at „Цена 3" from the menu, and saved.
    const saved = await w.call('PUT', `/warehouse/movement/${id}`, {
      lines: [{ productId: String(w.bolt._id), quantity: 2, unitCost: 3.5, totalCost: 7 }], totalAmount: 7,
    })
    expect(saved.status).toBe(200)

    const read = await w.call('GET', `/warehouse/movement/${id}`)
    expect(read.status).toBe(200)
    expect([read.json.stockMovement.lines[0].unitCost, read.json.stockMovement.lines[0].totalCost]).toEqual([3.5, 7])
  }, 60_000)
})
