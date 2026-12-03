import { test, expect, type Locator, type Page } from '@playwright/test'
import { signInForUx, uxApi } from './helpers/ux-budget'
import { openSelect } from './helpers/vuetify'

/**
 * „Цена на изписване" in the Bulgarian UI (owner, 2026-12-03). On a dispatch and on a transfer, the tag icon before a
 * line's Unit Cost — the one an invoice line has before its price — lists what the article can go out at: its average
 * cost where the goods leave and its purchase price, then its selling price and every named price
 * (`/pricing/options?all=true`). The one picked is the line's price. A receipt and an adjustment price their lines by
 * hand, as before, and offer no such menu.
 *
 * What the pick does not do is held too: the goods leave at what they cost where they were (a dispatch moves no
 * average), and a transfer between our own warehouses arrives at that cost (#778), whatever price the line shows.
 *
 * Every test makes an article of its own, with ten on the shelf of the seed's default warehouse at 2.40.
 */

type Api = Awaited<ReturnType<typeof uxApi>>

interface World {
  api: Api
  /** The seed's default warehouse, where the article's stock is. */
  main: any
  /** Another of our own warehouses: a transfer's destination. */
  other: any
  article: any
}

const today = () => new Date().toISOString().split('T')[0]
const PICKER = 'Избор на цена на изписване'

async function world(tag: string): Promise<World> {
  const api = await uxApi()
  const stamp = `${tag}-${Date.now().toString(36)}`
  const ours = ((await api.get('/warehouse/warehouse?size=100')).warehouses as any[]).filter((w) => !w.isExternal)
  const main = ours.find((w) => w.isDefault) || ours[0]
  const other = ours.find((w) => w._id !== main._id && w.type === 'store') || ours.find((w) => w._id !== main._id)
  expect(other, 'a second warehouse of our own in the seed').toBeTruthy()
  // Bought at 2.50 and sold at 4.00, with a wholesale price and a „Цена 3" slot.
  const { product } = await api.post('/warehouse/product', {
    sku: `E2E-DP-${stamp}`, name: `E2E изписване ${stamp}`, category: 'General', type: 'goods', unit: 'pcs',
    purchasePrice: 2.5, sellingPrice: 4, taxRate: 20,
    priceTiers: [
      { name: 'Цена на едро', percent: 28, finalPrice: 3.2, manualOverride: true },
      { name: 'Цена 3', percent: 40, finalPrice: 3.5, manualOverride: true },
    ],
  })
  const { stockMovement } = await api.post('/warehouse/movement', {
    type: 'receipt', date: today(), toWarehouseId: main._id,
    lines: [{ productId: product._id, quantity: 10, unitCost: 2.4, totalCost: 24 }], totalAmount: 24,
  })
  const confirmed = await api.post(`/warehouse/movement/${stockMovement._id || stockMovement.id}/confirm`)
  expect(confirmed.stockMovement?.status).toBe('completed')
  return { api, main, other, article: product }
}

const levelOf = async (w: World, warehouseId: string) =>
  ((await w.api.get(`/warehouse/stock-level?productId=${w.article._id}&warehouseId=${warehouseId}&size=5`)).stockLevels || [])[0]
const movementOf = async (w: World, id: string) => (await w.api.get(`/warehouse/movement/${id}`)).stockMovement
const actions = (page: Page) => page.locator('.form-actions-bar')

async function pickType(page: Page, name: string) {
  await openSelect(page, /^Тип/)
  await page.getByRole('option', { name, exact: true }).click()
}

/** A warehouse, chosen in the select named `label`, from that select's own list (it is virtual: scrolled to it). */
async function choose(page: Page, label: RegExp, name: string) {
  await openSelect(page, label)
  const list = page.getByRole('listbox', { name: label })
  const option = list.getByRole('option', { name, exact: true })
  await list.hover()
  await expect(async () => {
    if (await option.count()) return
    await page.mouse.wheel(0, 240)
    throw new Error(`„${name}" is not among the rendered options yet`)
  }).toPass({ timeout: 15000, intervals: [100] })
  await option.click()
}

/** The article on the first line; answers the line. */
async function pickArticle(page: Page, w: World): Promise<Locator> {
  const line = page.locator('tbody tr').first()
  await line.getByPlaceholder('Търсете продукти...').pressSequentially(w.article.sku, { delay: 10 })
  await page.locator('.v-overlay--active .v-list-item').filter({ hasText: w.article.sku }).first().click()
  return line
}

/** A new movement of `type` out of the default warehouse (and into `to`), with the article on its first line. */
async function newMovement(page: Page, w: World, type: string, to?: string) {
  await signInForUx(page)
  await page.goto('/inventory/movements/new', { waitUntil: 'networkidle' })
  await pickType(page, type)
  await choose(page, /От склад/, w.main.name)
  if (to) await choose(page, /Към склад/, to)
  const line = await pickArticle(page, w)
  const picker = line.getByRole('button', { name: PICKER })
  // The Unit Cost cell: the one holding the picker. (A `has` locator is matched inside the cell, so it names the button
  // from the page, not from the row.)
  const cost = line.locator('td', { has: page.getByRole('button', { name: PICKER }) }).locator('input')
  return { line, picker, cost }
}

async function saveAndConfirm(page: Page): Promise<string> {
  const confirmed = page.waitForResponse((r) => r.request().method() === 'POST' && r.url().includes('/confirm'))
  await actions(page).getByRole('button', { name: 'Запази и потвърди' }).click()
  expect((await confirmed).status()).toBe(200)
  await page.waitForURL(/\/inventory\/movements\/[0-9a-f]{24}/)
  return page.url().match(/movements\/([0-9a-f]{24})/)![1]
}

test.describe('the discharge price of a movement line (Bulgarian UI)', () => {
  test('a dispatch: the tag icon lists the article\'s prices, the one picked prices the line, and the goods leave at their cost', async ({ page }) => {
    const w = await world('dispatch')
    const { line, picker, cost } = await newMovement(page, w, 'Експедиция')

    // The line starts where the goods leave: what is on the shelf, at its average.
    await expect.poll(async () => Number(await cost.inputValue()), { timeout: 10000 }).toBe(2.4)
    await line.locator('input[type="number"]').first().fill('3')

    await picker.click()
    const menu = page.locator('.v-overlay--active .v-list').filter({ hasText: PICKER })
    // The average where the goods leave and the purchase price, then what the article sells at. (A retrying
    // assertion: while the menu opens, its rows are in the page with their text still hidden.)
    await expect(menu.locator('[data-price-key]')).toHaveText([
      /Средна Цена\s*2\.40 EUR/,
      /Покупна цена\s*2\.50 EUR/,
      /Продажна цена\s*4\.00 EUR/,
      /Цена на едро\s*3\.20 EUR/,
      /Цена 3\s*3\.50 EUR/,
    ])
    // The line's price is the one marked.
    await expect(menu.locator('[data-price-key="cost-average"]')).toHaveClass(/v-list-item--active/)

    await menu.locator('[data-price-key]').filter({ hasText: 'Цена на едро' }).click()
    await expect(menu).toBeHidden()
    await expect(cost).toHaveValue('3.20')
    // The line's total follows: 3 × 3.20.
    await expect(line).toContainText('9.60 €')

    // Opened again, it marks the price the line now has.
    await picker.click()
    await expect(menu.locator('[data-price-key]').filter({ hasText: 'Цена на едро' })).toHaveClass(/v-list-item--active/)
    await page.keyboard.press('Escape')

    const id = await saveAndConfirm(page)
    const movement = await movementOf(w, id)
    expect([movement.status, movement.lines[0].quantity, movement.lines[0].unitCost]).toEqual(['completed', 3, 3.2])
    expect(movement.lines[0].totalCost).toBeCloseTo(9.6, 6)
    // The goods left at their cost: seven stay on the shelf, at the same average.
    const level = await levelOf(w, w.main._id)
    expect([level.quantity, level.avgCost]).toEqual([7, 2.4])
  })

  test('a transfer: the picked price is the line\'s, and the goods arrive at what they cost where they left', async ({ page }) => {
    const w = await world('transfer')
    const { line, picker, cost } = await newMovement(page, w, 'Прехвърляне', w.other.name)
    await expect.poll(async () => Number(await cost.inputValue()), { timeout: 10000 }).toBe(2.4)
    await line.locator('input[type="number"]').first().fill('4')

    await picker.click()
    const menu = page.locator('.v-overlay--active .v-list').filter({ hasText: PICKER })
    await menu.locator('[data-price-key]').filter({ hasText: 'Продажна цена' }).click()
    await expect(cost).toHaveValue('4.00')
    await expect(line).toContainText('16.00 €')

    const id = await saveAndConfirm(page)
    const movement = await movementOf(w, id)
    expect([movement.status, movement.lines[0].quantity, movement.lines[0].unitCost]).toEqual(['completed', 4, 4])
    expect(movement.lines[0].totalCost).toBeCloseTo(16, 6)
    const [there, here] = [await levelOf(w, w.other._id), await levelOf(w, w.main._id)]
    expect([there.quantity, there.avgCost]).toEqual([4, 2.4])
    expect([here.quantity, here.avgCost]).toEqual([6, 2.4])
  })

  test('a receipt and an adjustment price their lines by hand: no discharge-price menu', async ({ page }) => {
    const w = await world('by-hand')
    await signInForUx(page)
    for (const type of ['Заприходяване', 'Корекция']) {
      await page.goto('/inventory/movements/new', { waitUntil: 'networkidle' })
      await pickType(page, type)
      const line = await pickArticle(page, w)
      await expect(line.getByRole('button', { name: PICKER })).toHaveCount(0)
    }
  })
})
