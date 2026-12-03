import { defineConfig, devices } from '@playwright/test'

const baseURL = process.env.BASE_URL || 'http://localhost:4001'

export default defineConfig({
  testDir: './tests',
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 1,
  workers: process.env.CI ? 1 : 4,
  timeout: 30000,
  reporter: 'html',
  use: {
    baseURL,
    trace: 'on-first-retry',
    screenshot: 'only-on-failure',
    actionTimeout: 10000,
  },
  projects: [
    {
      name: 'portal',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: [
        'auth.spec.ts',
        'oauth.spec.ts',
        'invite.spec.ts',
        'settings.spec.ts',
        'app-hub.spec.ts',
        'dashboard.spec.ts',
        'navigation.spec.ts',
        'locale.spec.ts',
        'api-json.spec.ts',
        // gjovanov/lgr#31 P2 — three shipped portal screens that had no spec at all.
        'audit-log.spec.ts',
        'digest.spec.ts',
        'backup.spec.ts',
        // Settings → Organization, saved: the company's own fields, and that nothing else changes.
        'org-settings-save.spec.ts',
        // FR-06 (#14): grouped with portal because it exercises the App Hub tile and the
        // cross-SPA redirects out of invoicing, not the invoicing grids themselves.
        'reports.spec.ts',
        // Multi-org sign-in: the org menu, the picker and per-tab orgs.
        'org-switcher.spec.ts',
        // The left navigation's header beside the app bar: collapsed, and on a phone.
        'shell-rail.spec.ts',
        // FR-30 G (#795): the first load: a clean sign-in page, one language, the drag library with its picker, caching.
        'first-load.spec.ts',
      ],
    },
    {
      // gjovanov/lgr#31 — API-only, no browser work, so it is kept out of `portal`: a
      // cross-tenant regression should be runnable (and readable) on its own in seconds.
      name: 'security',
      use: { ...devices['Desktop Chrome'], baseURL },
      // FR-14.37 (C15 §2): the Desktops endpoints belong here for the same reason the
      // cross-tenant spec does — they are the boundary, and a boundary regression should be
      // runnable on its own in seconds rather than behind twenty minutes of grids.
      testMatch: ['tenant-isolation.spec.ts', 'desktops-security.spec.ts'],
    },
    {
      /**
       * C15 §3 (FR-14.37) — the desktop shell, driven over WebView2's CDP endpoint.
       *
       * ⚠ Its own project because it shares nothing with the rest: no `baseURL` (it talks to the
       * stub hub on loopback) and no browser launched by Playwright (it attaches to a running app).
       *
       * ⚠ **Run it with `--workers=1`.** There is one app and one debugging port — C08's
       * single-instance plugin guarantees exactly that — so parallel workers fight over both. The
       * spec is `mode: 'serial'` internally, which orders ITS cases but does not stop a second
       * worker picking up another file alongside it; `fullyParallel: false` here plus the
       * `--workers=1` in `desktop-ci.yml` is what actually holds.
       *
       * ⚠ The timeout is generous on purpose: one case waits out the unreachable page's retry
       * backoff, which is the behaviour a till depends on when the shop's internet comes back.
       */
      name: 'desktop-app',
      testMatch: ['desktop-app.spec.ts'],
      fullyParallel: false,
      timeout: 180000,
      retries: 0,
    },
    {
      /**
       * FR-20 Part F.3 — a master, as a till on its LAN sees it: the API in its master role behind
       * a stand-in for the supervisor's LAN ingress, which stamps every request `lan` with a paired
       * desktop's token. `scripts/master-stack.ts` starts both and runs this project; without it
       * (no `E2E_MASTER_URL`) its specs skip.
       */
      name: 'master',
      use: { ...devices['Desktop Chrome'], baseURL: process.env.E2E_MASTER_URL || baseURL },
      testMatch: ['master-*.spec.ts'],
      // One master, one till: a file's tests in order (the PIN spec's backoff is the till's).
      fullyParallel: false,
    },
    {
      name: 'accounting',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['accounting.spec.ts', 'accounting-crud.spec.ts', 'account-form.spec.ts', 'fixed-asset-form.spec.ts', 'journal-entry-document.spec.ts'],
    },
    {
      /**
       * #814 (FR-25a): the screens that show imported books, on the org `scripts/nightly.ts` adds right after the seed
       * (`packages/tests/src/helpers/books-org.ts`). Its own project so that `accounting` stays runnable on the plain
       * seed: without that org (no `E2E_BOOKS_ORG`) these specs skip.
       */
      name: 'books',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['books-*.spec.ts'],
    },
    {
      name: 'invoicing-inventory',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['invoicing.spec.ts', 'invoicing-crud.spec.ts', 'invoicing-export.spec.ts', 'proforma-convert.spec.ts', 'offer.spec.ts', 'credit-notes-fix.spec.ts', 'invoice-stock-adjustment.spec.ts', 'bill-stock-receipt.spec.ts', 'bill-product-update.spec.ts', 'receipt-to-bill.spec.ts', 'receipt-product-update.spec.ts', 'payment-orders.spec.ts', 'cash-orders.spec.ts', 'cash-sales.spec.ts', 'cash-sale-invoice.spec.ts', 'orders-reservations.spec.ts', 'orders-product-autocomplete.spec.ts', 'reservations-page.spec.ts', 'order-forms.spec.ts', 'contact-inline-create.spec.ts', 'contact-aliases.spec.ts', 'contact-representative.spec.ts', 'party-identity-print.spec.ts', 'company-lookup.spec.ts', 'invoicing-product-autocomplete.spec.ts', 'tag-pricing.spec.ts', 'warehouse.spec.ts', 'warehouse-crud.spec.ts', 'inventory-count.spec.ts', 'external-warehouse.spec.ts', 'tags.spec.ts', 'movements-product-filter.spec.ts', 'product-stock-page.spec.ts', 'product-form.spec.ts', 'product-category.spec.ts', 'product-actions.spec.ts', 'products-price-columns.spec.ts', 'products-stock-sort.spec.ts', 'product-suppliers.spec.ts', 'product-suppliers-recorded.spec.ts', 'product-search.spec.ts', 'product-orders.spec.ts', 'product-ledger-sort.spec.ts', 'contact-ledger-search.spec.ts', 'contact-ledger-movements.spec.ts', 'stock-note-to-invoice.spec.ts', 'stock-validation.spec.ts', 'pos-transactions.spec.ts', 'pos-devices.spec.ts', 'pos-terminal.spec.ts', 'pos-printer-gate.spec.ts', 'pos-session-report.spec.ts', 'pos-redirects.spec.ts', 'till-only.spec.ts', 'roles.spec.ts', 'seller-manual-price.spec.ts', 'till-printer-walk.spec.ts', 'till-cart-leave.spec.ts', 'grid-url-state.spec.ts', 'document-lists.spec.ts', 'batch-email.spec.ts', 'movement-email.spec.ts', 'document-header-layout.spec.ts', 'document-form-actions.spec.ts', 'companion-documents.spec.ts', 'movement-discharge-price.spec.ts', 'collapsible-panels.spec.ts', 'order-tree.spec.ts', 'customer-order-tree.spec.ts', 'customer-order-print.spec.ts', 'customer-order-email.spec.ts', 'cash-register.spec.ts', 'reservation-supply.spec.ts', 'till-product-rows.spec.ts', 'translated-page.spec.ts', 'line-item-baseline.spec.ts', 'unsaved-after-save.spec.ts', 'late-search-answer.spec.ts', 'failures-said.spec.ts', 'list-report-export.spec.ts', 'line-identity.spec.ts', 'bg-walk.spec.ts', 'fields-and-dialogs.spec.ts', 'list-requests.spec.ts', 'count-form-scale.spec.ts', 'count-search.spec.ts'],
    },
    {
      // Needs a deterministic OCR sidecar — see the header of doc-import.spec.ts for how
      // to start the stub. Kept out of `invoicing-inventory` so a normal run isn't gated
      // on that extra process.
      name: 'doc-import',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['doc-import.spec.ts'],
      timeout: 180000,
    },
    {
      // FR-21 §8.3: the till on a fiscal device, the device page on an Eltrade, and FR-23's receipts
      // for payments on invoices. Needs
      // `scripts/eltrade-tcp-stub.ts` and a server run with FISCAL_TCP_ALLOW_LOOPBACK=1 — see the
      // header of either spec. Kept out of `invoicing-inventory` for the same reason doc-import is.
      // ⚠ Run it with `--workers=1`: the specs print on the one stub and use its one device row.
      name: 'cash-register-fiscal',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['cash-register-fiscal.spec.ts', 'cash-invoice-receipts.spec.ts', 'cash-invoice-refunds.spec.ts', 'cash-invoice-text-receipts.spec.ts', 'storno-in-doubt.spec.ts', 'till-partial-storno.spec.ts', 'eltrade-device-page.spec.ts'],
      fullyParallel: false,
    },
    {
      name: 'payroll',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['payroll.spec.ts', 'payroll-crud.spec.ts'],
    },
    {
      name: 'hr',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['hr.spec.ts', 'hr-crud.spec.ts'],
    },
    {
      name: 'crm',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['crm.spec.ts', 'crm-crud.spec.ts'],
    },
    {
      name: 'erp',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['erp.spec.ts', 'erp-crud.spec.ts'],
    },
    {
      name: 'new-modules',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['new-modules-smoke.spec.ts'],
    },
    {
      /**
       * FR-22 click budgets: each spec walks one of the staff's daily paths in the Bulgarian UI
       * and records what it costs (clicks, typed fields, page loads). A laptop viewport, because
       * that is where the regal staff work and where a row that fits at 1920 does not.
       * `bun run ux:report` turns the results into the budgets table.
       */
      name: 'ux-budgets',
      use: { ...devices['Desktop Chrome'], baseURL, viewport: { width: 1366, height: 768 } },
      testMatch: ['ux-budgets/**/*.spec.ts'],
      fullyParallel: false,
    },
    {
      // #493's acceptance: a walk on a DEPLOYED build, run by hand (`--project=field-walk`), skipped without WALK_ORG.
      name: 'field-walk',
      use: { ...devices['Desktop Chrome'], baseURL },
      testMatch: ['field-walk-*.spec.ts'],
    },
    {
      name: 'full-walkthrough',
      use: {
        ...devices['Desktop Chrome'],
        baseURL: process.env.BASE_URL || 'https://lgrai.app',
        video: 'on',
        viewport: { width: 1920, height: 1080 },
        actionTimeout: 15000,
      },
      testMatch: ['full-walkthrough.spec.ts'],
      timeout: 600000,
      retries: 0,
    },
  ],
  webServer: process.env.CI || process.env.BASE_URL
    ? undefined
    : {
        command: 'cd ../.. && bun run start',
        url: 'http://localhost:4001',
        reuseExistingServer: true,
        timeout: 60000,
      },
})
