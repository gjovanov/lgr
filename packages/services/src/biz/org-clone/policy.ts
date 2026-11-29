/**
 * What a test copy of an org holds, and what it never does.
 *
 * ⚠ IMPORT-PURE. This file is the answer to "may this kind of record leave the real org?" and it
 * is read by the engine, by the CLI and by the test that makes every model with an `orgId` take a
 * side (`org-clone-policy.flow.test.ts`), so a model added next month cannot be copied into a test
 * org, or left out of one, by default.
 */

/**
 * Models that are NEVER copied, wiped by a sync or synced, with the reason. The reasons fall into
 * five kinds, and each is a hazard that is invisible until it is expensive:
 *
 * - **Files and archives** (owner, 2026-11-09: "without its backups/archives and documents"). The
 *   copy carries no file store at all, so no row that points into one: its rows would be links to
 *   files that are not there, and a delete from the test org must never be able to reach a file of
 *   the real one.
 * - **Hardware.** A fiscal device or a workstation is a binding to a physical till. A test org that
 *   inherited one could print a REAL fiscal receipt on it, which is a legal event.
 * - **Devices and credentials.** Enrolments and keys belong to the org they were issued in.
 * - **People's access.** Invites carry a globally unique code that would admit someone to the test
 *   org by a link meant for the real one.
 * - **Logs and inboxes about real people.**
 */
export const NEVER_CLONED: Readonly<Record<string, string>> = {
  ArchiveUnit: 'archives: the copy carries no file store',
  DocFile: 'documents: the copy carries no file store',
  File: 'documents: the copy carries no file store',
  FiscalDevice: 'hardware: a test org must never be able to print on a real till',
  Workstation: 'hardware: bound to a till and its fiscal device',
  Desktop: 'an enrolled desktop belongs to the org it enrolled in',
  DesktopEnrollmentCode: 'an enrolment credential',
  DesktopEnrollmentKey: 'an enrolment credential',
  DesktopEnrollmentKeyUse: "an enrolment credential's use",
  Invite: 'access: carries a globally unique code that would admit someone to the test org',
  OAuthHandoff: 'a one-time sign-in credential',
  Code: 'a one-time activation credential',
  EmailLog: 'a log of mail sent to real people',
  Notification: "a person's inbox",
  PersonalDataKey: 'sealed personal data (FR-25): its key row is never copied, and a source that holds one is refused unless it keeps books, whose payroll stays out of the copy',
  PostingJob: 'an owed journal entry (FR-29.15): the copy carries its documents and their entries as they stand, and owes nothing it did not do',
}

/**
 * FR-25 R7: what an org that keeps a legal entity's books (`settings.accounting.books.mode: 'books'`)
 * never lets into a test copy, on top of `NEVER_CLONED`. Its accounting IS the company's ledger: the
 * entries, the chart and the analytic tree (which names every customer and supplier the accountant
 * keeps), the VAT files, and what the ledger's records point at. A store org that keeps a share of
 * split books is such an org, so the testers' copy of a shop keeps its shop and never its books.
 *
 * Applied by the SOURCE's mode, read fresh on every run. An org that keeps its own books the ordinary
 * way (a demo org with entries LGR posted) is copied exactly as before. What a copy already holds is
 * never deleted by a sync, so the policy must be deployed before the first books reach a store org;
 * what an earlier copy took anyway is taken out by `purgeCopiedBooks` (`org-clone.ts purge-books`).
 * The books' own audit entries are left out with them (`BOOKS_AUDIT_MODULES`).
 * Contacts stay carried: a store's customers and suppliers are the shop's, whoever made the card. So
 * do fiscal years and periods: they are the calendar, not the ledger, and a store's own years, typed
 * in before it kept books, were copied long ago. Counted as books, they would read as a leak.
 *
 * The company's payroll is part of it (owner, 2026-11-20: payroll lives in the split's home). Its
 * people are sealed under the org's `PersonalDataKey`, which no copy ever gets, and a person is never
 * test data: so every model the payroll keeps stays out, the sealed ones (`SEALED_PATHS` in
 * `personal-data/restore.ts`) and those that only name a person (a leave balance, a timesheet). That
 * is what lets a books org that holds a key be copied at all (`refusedSourceModels`).
 */
export const BOOKS_NEVER_CLONED: Readonly<Record<string, string>> = {
  AbsenceEntry: "the company's payroll: a person's absences, sick leave sealed",
  Account: "the company's books: the chart",
  AccountingAnalytic: "the company's books: the analytic tree names every customer and supplier",
  BankAccount: "the company's books: its bank accounts and their balances",
  BankReconciliation: "the company's books: reconciliations of its bank accounts",
  Employee: "the company's payroll: its people, sealed under a key the copy never gets",
  EmploymentContract: "the company's payroll: a person's employment and pay, sealed",
  FixedAsset: "the company's books: its fixed assets",
  GroupCostOverride: "the company's books: the accountant's unit cost of a goods group from a day on",
  Journal: "the company's books: its journals",
  JournalEntry: "the company's books: the ledger",
  LeaveBalance: "the company's payroll: a person's leave",
  PayrollElement: "the company's payroll: what a line of its payslips is, the accountant's set-up",
  PayrollRun: "the company's payroll: each person's month, sealed",
  Payslip: "the company's payroll: what one person received, sealed",
  PostingRule: "the company's books: how its documents are booked, the accountant's rules",
  ProductGroupMap: "the company's books: the accounting group each product books to",
  TaxReturn: "the company's books: its VAT returns and payroll declarations",
  Timesheet: "the company's payroll: a person's hours",
  VatRegisterEntry: "the company's books: its VAT registers",
}

/**
 * The books' own lines in an audit trail that is otherwise copied: what the accounting and the payroll of an org that
 * keeps books write about themselves. They are the books as much as the rows they are about: an entry corrected by hand
 * names the amounts it changed, a group's cost override the unit cost and the reason typed, a payroll reveal the run it
 * opened and the reason typed. Taken by module, so an entry those modules start writing later is the books' too. The
 * rest of the trail (the shop's documents, its stock, who signed in) is the shop's, and is copied as before.
 */
export const BOOKS_AUDIT_MODULES: readonly string[] = ['accounting', 'payroll']

/** One part of the company's books, as rows of one model: all of them (`filter` empty), or the ones `filter` picks. */
export interface BooksPart {
  model: string
  filter: Readonly<Record<string, unknown>>
  reason: string
}

/** Whether an org keeps a legal entity's books, its own or a share of a split (FR-25 §3.1, R7). */
export const keepsBooks = (org: { settings?: any } | null | undefined): boolean => org?.settings?.accounting?.books?.mode === 'books'

/** What a copy of `source` never holds, and why: `NEVER_CLONED`, and the books when it keeps them. */
export function neverClonedFor(source: { settings?: any } | null | undefined): Readonly<Record<string, string>> {
  return keepsBooks(source) ? { ...NEVER_CLONED, ...BOOKS_NEVER_CLONED } : NEVER_CLONED
}

/**
 * The company's books, part by part, as a copy of `source` never holds them (none for an org that does not keep books):
 * every row of each `BOOKS_NEVER_CLONED` model, and the audit entries of its accounting and payroll
 * (`BOOKS_AUDIT_MODULES`). What `scanCopyForBooks` looks for in a copy, and what `purgeCopiedBooks` takes out of one.
 */
export function booksParts(source: { settings?: any } | null | undefined): BooksPart[] {
  if (!keepsBooks(source)) return []
  return [
    ...Object.entries(BOOKS_NEVER_CLONED).map(([model, reason]) => ({ model, filter: {}, reason })),
    { model: 'AuditLog', filter: { module: { $in: [...BOOKS_AUDIT_MODULES] } }, reason: "the company's books: the audit trail of its accounting and payroll" },
  ]
}

/**
 * The rows of a carried model that a copy of `source` takes, as a filter on the source's rows: all of them (`{}`), less
 * any part of the books that model holds (`booksParts`). A model that is the books' whole is never read at all.
 */
export function carriedRows(model: string, source: { settings?: any } | null | undefined): Record<string, unknown> {
  const parts = booksParts(source).filter(p => p.model === model && Object.keys(p.filter).length)
  return parts.length ? { $nor: parts.map(p => ({ ...p.filter })) } : {}
}

/**
 * Seeded when missing, never overwritten and never wiped by a sync. A membership is access, and who
 * may enter the test org is decided there, not by a sync from the real one; a role (FR-27) is
 * matched by its name, so a person's role in the test org stays the test org's. The
 * apps an org has enabled are its own switches, and the app creates them by itself the first time
 * anyone opens the app hub, so a copy made after a reset finds them already there: matched by app.
 */
export const SEED_ONLY: readonly string[] = ['User', 'Role', 'OrgApp']

/**
 * Kept by a reset (the wipe that precedes the first copy into an org that already exists): access,
 * enrolled devices and their hardware, none of which is "data" a copy replaces. A person who was
 * signed into the org before still is.
 */
export const KEPT_ON_RESET: readonly string[] = [
  'User', 'Role', 'Invite',
  'Desktop', 'DesktopEnrollmentCode', 'DesktopEnrollmentKey', 'DesktopEnrollmentKeyUse',
  'FiscalDevice', 'Workstation',
]

/**
 * A source org that holds any of these is refused: the engine does not know how to copy them safely.
 * A wipe (`resetOrgData`) refuses a test org that holds one, too.
 */
export const REFUSED_SOURCE_MODELS: readonly string[] = ['PersonalDataKey']

/**
 * What refuses this source. Nothing, for an org that keeps books: its copy leaves out every model the
 * payroll keeps (`BOOKS_NEVER_CLONED`), so the key it holds seals nothing a copy would carry. Read
 * from the source's mode on every run: an org that stops keeping books is refused again.
 */
export function refusedSourceModels(source: { settings?: any } | null | undefined): readonly string[] {
  return keepsBooks(source) ? [] : REFUSED_SOURCE_MODELS
}

/**
 * A deep copy of the plain objects and arrays of a document, with every other value (an ObjectId, a
 * Date, a Buffer) carried by reference. Not a JSON round trip: that would turn an ObjectId into a
 * string and a Date into its text, and the copy would hold the wrong types.
 */
export function clonePlain<T>(v: T): T {
  if (Array.isArray(v)) return v.map(clonePlain) as unknown as T
  if (v && typeof v === 'object') {
    const proto = Object.getPrototypeOf(v)
    if (proto === Object.prototype || proto === null) {
      const out: Record<string, unknown> = {}
      for (const [k, x] of Object.entries(v as Record<string, unknown>)) out[k] = clonePlain(x)
      return out as T
    }
  }
  return v
}

/**
 * The models a copy carries, given every model with an `orgId` that a backup would bundle, and, when
 * given, the source org: one that keeps a legal entity's books carries none of them (`neverClonedFor`).
 */
export function clonedModels(tenantModels: readonly string[], source?: { settings?: any } | null): string[] {
  const never = neverClonedFor(source)
  return tenantModels.filter(m => !(m in never)).sort()
}

/** The order a copy writes in: the models others point at come first; the rest alphabetically. */
export function copyOrder(models: readonly string[]): string[] {
  const first = ['Role', 'User']
  return [...first.filter(m => models.includes(m)), ...models.filter(m => !first.includes(m)).sort()]
}

/**
 * The settings a test copy of a company starts with, from the real one's. Everything that makes
 * the org behave like the company (currency, tax, time zone, locale, payroll, inventory, the
 * till's switches) is kept; everything that reaches OUT of the org is dropped:
 *
 * - the daily digest (it mails people) and the nightly backup (it fills a disk and a Drive),
 * - integrations' tokens, the desktop/node enrolment switches,
 * - the link to a legal entity's books (`accounting.books`): the one place an org knows of another.
 */
export function testOrgSettings(source: any): any {
  const s = clonePlain(source ?? {})
  delete s.integrations
  delete s.desktop
  delete s.node
  if (s.accounting) delete s.accounting.books
  s.dailyDigest = { enabled: false, recipients: [] }
  s.backup = { enabled: false }
  s.environment = 'dev'
  return s
}

/**
 * What an EXISTING org gets when it becomes a test copy: only the switches that reach out are
 * turned off. Its own settings (the till's printer gate among them) stay as its owner set them.
 */
export const OUTWARD_SWITCHES_OFF = {
  'settings.environment': 'dev',
  'settings.dailyDigest.enabled': false,
  'settings.dailyDigest.recipients': [] as unknown[],
  'settings.backup.enabled': false,
} as const

/** The company's identity: copied onto a test org from the real one, so a printed document reads as the company's. */
export const IDENTITY_FIELDS = ['description', 'taxNumber', 'vatNumber', 'email', 'phone', 'website', 'representative', 'placeOfIssue', 'activityCode', 'addresses', 'bankDetails'] as const
