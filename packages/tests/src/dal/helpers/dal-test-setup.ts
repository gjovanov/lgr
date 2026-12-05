import type { RepositoryRegistry } from 'dal'
import { setupTestDB, teardownTestDB } from '../../setup'

/**
 * Backing for the repository tests in `../repos`.
 *
 * ⚠ It used to set up two backends, Mongo and SQLite, so those suites could assert parity between
 * them — which is what the directory's old name, `parity`, meant. `dal-sqlite` was the desktop's
 * local mode and is gone (FR-14.34), so the SQLite half went with it. What remains still goes
 * through **`dal`'s own interface** rather than reaching for `dal-mongo` directly, which is what
 * makes those 70 test bodies cover the interface at all — they are not redundant with the
 * integration suites, and none of them was deleted.
 *
 * They run on the database every other test file gets from `setupTestDB()`: the run's shared replica
 * set, or one of the file's own (#1021). Each file used to start a `MongoMemoryServer` and build every
 * collection and index on it: the refcount meant to share one server across files was per file, since
 * `--parallel` gives each file its own module registry.
 */

/** A RepositoryRegistry over the test database. Pair each call with {@link releaseMongoRepos}. */
export async function setupMongoRepos(): Promise<RepositoryRegistry> {
  await setupTestDB()
  const { createMongoRepositories } = await import('dal-mongo')
  return createMongoRepositories({ backend: 'mongo' })
}

/**
 * No-op for between-test cleanup in MongoDB.
 * Tests use unique orgIds for isolation so no cleanup is needed.
 */
export async function teardownMongo(): Promise<void> {
  // Intentionally empty
}

/** Generate a 24-char hex string compatible with MongoDB ObjectId */
function fakeObjectId(): string {
  const hex = '0123456789abcdef'
  let id = ''
  for (let i = 0; i < 24; i++) id += hex[Math.floor(Math.random() * 16)]
  return id
}

/**
 * Create a test org and return its ID.
 *
 * `ownerId` is a 24-char hex string: a valid ObjectId, and deliberately not a Mongoose
 * `ObjectId` instance, because these tests speak to the backend-agnostic `dal` interface.
 */
export async function createTestOrg(repos: RepositoryRegistry): Promise<string> {
  const ownerId = fakeObjectId()
  const org = await repos.orgs.create({
    name: 'Test Org',
    slug: `test-org-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    ownerId,
    settings: {
      baseCurrency: 'EUR',
      fiscalYearStart: 1,
      dateFormat: 'DD.MM.YYYY',
      timezone: 'Europe/Berlin',
      locale: 'en',
      taxConfig: { vatEnabled: true, defaultVatRate: 18, vatRates: [], taxIdLabel: 'VAT ID' },
      payroll: { payFrequency: 'monthly', socialSecurityRate: 0, healthInsuranceRate: 0, pensionRate: 0 },
      modules: ['accounting'],
    },
    subscription: { plan: 'professional', maxUsers: 50, status: 'active', cancelAtPeriodEnd: false },
  } as any)
  return org.id
}

/**
 * Release this suite's hold on the test database (`teardownTestDB()` counts the holds).
 *
 * ⚠ It must run: a replica set of the file's own (no shared one) removes its data directory inside
 * `stop()`, not on exit. When these suites started servers of their own and never stopped them, every
 * run left ~300 MB in `%TEMP%/mongo-mem-*`. A killed run still skips it: `scripts/clean-mongo-mem.ts`.
 */
export async function releaseMongoRepos(): Promise<void> {
  await teardownTestDB()
}
