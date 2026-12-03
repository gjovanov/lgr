import { test, expect } from '@playwright/test'
import { readFileSync } from 'node:fs'
import { signInForUx } from './helpers/ux-budget'
import { apiGet, apiLogin, apiPost, type ApiSession } from './helpers/api'
import { draftDocument } from './helpers/draft-document'
import { collectDownloads, printDialog } from './helpers/form-action-bars'
import { listGeometry } from './helpers/list-geometry'

/**
 * A sales document's companion documents in the Bulgarian UI (owner, 2026-12-03): „Декларация за съответствие"
 * (CERT-…) and „Приемо-предавателен протокол" (PPP-…).
 *
 *   - The Print dialog says, under each box, the number the document already carries for it, or that the first print
 *     gives one.
 *   - A companion downloads under its own number, and a reprint is the same document: the same number, the same file
 *     name, nothing drawn from the series.
 *   - The sales list links both by number in its column „Свързани документи", each downloading that PDF, under the
 *     document a row was made from when it has one; the list still fits 1366 px with its rows one line tall
 *     (FR-22.23). A column of their own did not: its header alone took 127 px.
 *
 * The numbering itself (first print, reprint, concurrent prints, edits and copies that cannot set one) is held against
 * the routes in `integration/companion-documents.flow`; this spec holds the screens to it.
 */
test.use({ viewport: { width: 1366, height: 768 } })

const API = process.env.BASE_URL || 'http://localhost:4001'
const NOT_YET = 'Още няма номер: дава се при първия печат'
const CERT = /^CERT-\d{4}-\d{5}$/
const PPP = /^PPP-\d{4}-\d{5}$/

/** An issued sales invoice, made through the API; answers its id and its issued number. */
async function issuedInvoice(session: ApiSession): Promise<{ id: string; number: string }> {
  const draft = await draftDocument('invoice', 'outgoing', `E2E companion ${Date.now().toString(36)}`)
  const sent = await apiPost(session, `/invoices/${draft.id}/send`, {})
  expect(sent.status, `issue: ${sent.status}`).toBeLessThan(300)
  const { invoice } = await apiGet(session, `/invoices/${draft.id}`)
  expect(invoice.status).not.toBe('draft')
  return { id: draft.id, number: invoice.invoiceNumber }
}

/** A companion printed through the API, as the Print dialog asks for it; answers the number the print said. */
async function printedThroughApi(session: ApiSession, id: string, doc: 'certificate' | 'ppprotocol'): Promise<string> {
  const res = await fetch(`${API}/api/org/${session.orgId}/invoicing/export/${id}?format=xlsx&doc=${doc}&locale=bg`, {
    headers: { Authorization: `Bearer ${session.token}` },
  })
  expect(res.status).toBe(200)
  return decodeURIComponent(res.headers.get('x-document-number') || '')
}

/** An invoice made from an issued proforma, itself issued: its row names the proforma. Answers its id and number. */
async function invoiceFromProforma(session: ApiSession): Promise<{ id: string; number: string; proforma: string }> {
  const draft = await draftDocument('proforma', 'outgoing', `E2E companion PRF ${Date.now().toString(36)}`)
  expect((await apiPost(session, `/invoices/${draft.id}/send`, {})).status).toBeLessThan(300)
  const proforma = (await apiGet(session, `/invoices/${draft.id}`)).invoice.invoiceNumber
  const converted = await apiPost(session, `/invoices/${draft.id}/convert`, {})
  expect(converted.status, `convert: ${converted.status}`).toBeLessThan(300)
  const made = (await converted.json()).invoice
  const id = String(made._id || made.id)
  expect((await apiPost(session, `/invoices/${id}/send`, {})).status).toBeLessThan(300)
  return { id, number: (await apiGet(session, `/invoices/${id}`)).invoice.invoiceNumber, proforma }
}

/** The numbers the document stores for its companions. */
async function stored(session: ApiSession, id: string) {
  const { invoice } = await apiGet(session, `/invoices/${id}`)
  return { certificate: invoice.certificateNumber ?? null, ppprotocol: invoice.ppProtocolNumber ?? null }
}

test.describe('companion documents (Bulgarian UI)', () => {
  test('the Print dialog says each one\'s number: the first print gives it, a reprint keeps it and its file name', async ({ page }) => {
    const session = await apiLogin()
    const inv = await issuedInvoice(session)
    await signInForUx(page)
    const downloads = collectDownloads(page)
    await page.goto(`/invoicing/invoices/${inv.id}/edit`, { waitUntil: 'networkidle' })

    await page.getByTestId('print-options').click()
    const dialog = printDialog(page)
    await expect(dialog).toBeVisible()
    // Never printed: neither has a number yet, and the dialog says when one comes.
    await expect(dialog.getByTestId('companion-number-certificate')).toHaveText(NOT_YET)
    await expect(dialog.getByTestId('companion-number-ppprotocol')).toHaveText(NOT_YET)

    // The first print of the declaration (in Excel: the same numbering, no PDF renderer needed).
    await dialog.getByRole('radio', { name: /excel/i }).check()
    await dialog.getByRole('checkbox', { name: 'Декларация за съответствие' }).check()
    await dialog.getByTestId('export-confirm').click()
    await expect.poll(() => downloads.length, { timeout: 60000 }).toBe(2)
    const first = await stored(session, inv.id)
    expect(first.certificate).toMatch(CERT)
    expect(first.ppprotocol).toBeNull()
    // The document under its number, the declaration under its own.
    expect(downloads.map((d) => d.suggestedFilename())).toEqual([`${inv.number}.xlsx`, `${first.certificate}.xlsx`])

    // Opened again, the dialog names it at once: the print said the number.
    await page.getByTestId('print-options').click()
    await expect(dialog).toBeVisible()
    await expect(dialog.getByTestId('companion-number-certificate')).toContainText(first.certificate)
    await expect(dialog.getByTestId('companion-number-ppprotocol')).toHaveText(NOT_YET)

    // A reprint: the same declaration, under the same number and the same file name.
    await dialog.getByRole('checkbox', { name: 'Декларация за съответствие' }).check()
    await dialog.getByTestId('export-confirm').click()
    await expect.poll(() => downloads.length, { timeout: 60000 }).toBe(4)
    expect(downloads[3].suggestedFilename()).toBe(`${first.certificate}.xlsx`)
    expect(await stored(session, inv.id)).toEqual(first)

    // Read again from the document after a reload.
    await page.reload({ waitUntil: 'networkidle' })
    await page.getByTestId('print-options').click()
    await expect(dialog.getByTestId('companion-number-certificate')).toContainText(first.certificate)
  })

  test('the sales list links both by number, each the same PDF on every click, and still fits 1366 px', async ({ page }) => {
    const session = await apiLogin()
    const printed = await issuedInvoice(session)
    const cert = await printedThroughApi(session, printed.id, 'certificate')
    const ppp = await printedThroughApi(session, printed.id, 'ppprotocol')
    expect(cert).toMatch(CERT)
    expect(ppp).toMatch(PPP)
    // The fullest cell: the proforma an invoice was made from, and both companions under it.
    const dense = await invoiceFromProforma(session)
    const denseCert = await printedThroughApi(session, dense.id, 'certificate')
    const densePpp = await printedThroughApi(session, dense.id, 'ppprotocol')
    const plain = await issuedInvoice(session)

    await signInForUx(page)
    // The newest documents lead the list: all three are on its first page.
    await page.goto('/invoicing/invoices', { waitUntil: 'networkidle' })
    const head = page.locator('.v-data-table thead')
    await expect(head).toContainText('Свързани документи')
    await expect(head).not.toContainText('Допълнителни документи')
    const row = (number: string) => page.locator('.v-data-table tbody tr').filter({ hasText: number })
    await expect(row(printed.number).getByRole('button', { name: cert })).toBeVisible()
    await expect(row(printed.number).getByRole('button', { name: ppp })).toBeVisible()
    await expect(row(plain.number)).toHaveCount(1)
    await expect(row(plain.number).locator('[data-testid^="companion-"]')).toHaveCount(0)
    await expect(row(dense.number).getByRole('link', { name: dense.proforma })).toBeVisible()
    await expect(row(dense.number).getByRole('button', { name: denseCert })).toBeVisible()
    await expect(row(dense.number).getByRole('button', { name: densePpp })).toBeVisible()

    // With the cells filled, the list still fits a laptop, and three documents stacked keep a row as tall as one.
    const geo = await listGeometry(page)
    expect(geo.hidden, 'no sideways scroll at 1366 px').toBeLessThanOrEqual(1)
    expect(geo.tallest, 'every row is one line tall').toBeLessThan(2 * geo.lineHeight)
    const height = (number: string) => row(number).evaluate((tr) => (tr as HTMLElement).offsetHeight)
    expect(await height(dense.number), 'three stacked: as tall as a row with none').toBe(await height(plain.number))

    // Each link downloads its document as a PDF named by its number; a second click is the same document.
    for (const [number, doc] of [[cert, 'certificate'], [ppp, 'ppprotocol'], [cert, 'certificate']] as const) {
      const answered = page.waitForResponse((r) => r.url().includes(`/invoicing/export/${printed.id}`) && r.url().includes(`doc=${doc}`))
      const download = page.waitForEvent('download')
      await row(printed.number).getByRole('button', { name: number }).click()
      const response = await answered
      expect(response.status()).toBe(200)
      expect(response.headers()['content-type']).toContain('application/pdf')
      expect(decodeURIComponent(response.headers()['x-document-number'])).toBe(number)
      const file = await download
      expect(file.suggestedFilename()).toBe(`${number}.pdf`)
      expect(readFileSync((await file.path())!).subarray(0, 4).toString()).toBe('%PDF')
    }

    // Nothing was numbered again, and the list numbered nothing.
    expect(await stored(session, printed.id)).toEqual({ certificate: cert, ppprotocol: ppp })
    expect(await stored(session, dense.id)).toEqual({ certificate: denseCert, ppprotocol: densePpp })
    expect(await stored(session, plain.id)).toEqual({ certificate: null, ppprotocol: null })
  })
})
