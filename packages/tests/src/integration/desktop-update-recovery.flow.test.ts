import { describe, it, expect, beforeAll, afterAll, afterEach } from 'bun:test'
import { Elysia } from 'elysia'
import jwt from '@elysiajs/jwt'
import { config } from 'config'
import { Desktop } from 'db/models'
import { setupTestDB, teardownTestDB, clearCollections } from '../setup'
import { createTestOrg, createTestUser } from '../helpers/factories'
import { makeDesktopStub, enrollBody } from '../helpers/desktop-stub'
import { createApiApp } from '../../../api/src/api.js'
import {
  enrollDesktop,
  issueDesktopToken,
  mintEnrollmentCode,
  normalizeUpdateRecovery,
  updateRecoveryIsCurrent,
} from 'services/biz/desktop/desktop.service'

/**
 * lgr#999 — the report a desktop sends once when an update did not start: it crash-looped and
 * was rolled back to the last good version, it crash-looped with nothing to roll back to, or it
 * was installed with no rollback kept. It rides on `PUT /api/desktop/v1/self`, is stored on the
 * desktop's row, and the Desktops page shows it.
 *
 * The shell keeps a report until the answer says `updateRecovery: 'received'`, so what is asserted
 * here is that contract: acknowledged exactly when the hub took it, shown exactly while it still
 * describes the build the desktop runs, and only ever reachable with a desktop credential.
 *
 * ⚠ No `.rejects` / `.resolves` anywhere (CLAUDE.md).
 */

let app: any

beforeAll(async () => {
  await setupTestDB()
  app = createApiApp()
})
afterAll(async () => { await teardownTestDB() })
afterEach(async () => { await clearCollections() })

const userSigner = (new Elysia().use(jwt({ name: 'jwt', secret: config.jwt.secret })) as any).decorator.jwt

async function seedOrg() {
  const org = await createTestOrg()
  const admin = await createTestUser(org._id, { role: 'admin' } as any)
  const member = await createTestUser(org._id, { role: 'member', permissions: ['invoicing.read'] } as any)
  const orgId = String(org._id)
  const code = await mintEnrollmentCode(orgId, String(admin._id), 'https://lgr.example')
  const stub = makeDesktopStub()
  const enrolled = await enrollDesktop({ ...enrollBody(stub, { appVersion: '0.2.0' }), code: code.code } as any)
  const aud = 'http://localhost/api/desktop/v1/token'
  const { token: desktopToken } = await issueDesktopToken(stub.assertion({ sub: enrolled.desktopId, audience: aud }), aud)

  const userToken = async (u: any) =>
    userSigner.sign({
      id: String(u._id), email: u.email, username: u.username,
      firstName: u.firstName, lastName: u.lastName, role: u.role,
      orgId, permissions: [...(u.permissions ?? [])],
    })

  return {
    orgId,
    desktopId: enrolled.desktopId as string,
    desktopToken,
    adminToken: await userToken(admin),
    memberToken: await userToken(member),
  }
}

const call = (path: string, init: RequestInit = {}) =>
  app.handle(new Request(`http://localhost${path}`, init))

const auth = (token: string) => ({ authorization: `Bearer ${token}` })

/** `PUT /self` as the shell sends it, with the desktop's own credential. */
async function reportSelf(token: string, body: Record<string, unknown>) {
  const res = await call('/api/desktop/v1/self', {
    method: 'PUT',
    headers: { ...auth(token), 'content-type': 'application/json' },
    body: JSON.stringify(body),
  })
  return { status: res.status, body: (await res.json()) as any }
}

const stored = async (desktopId: string) => ((await Desktop.findById(desktopId).lean()) as any)?.updateRecovery

/** Unix seconds, as the shell's clock writes `at`. */
const AT = 1_790_000_000

describe('PUT /api/desktop/v1/self takes the report (lgr#999)', () => {
  it('stores a rollback with what it says, and tells the desktop it has it', async () => {
    const { desktopId, desktopToken } = await seedOrg()
    // The rolled-back build reports from the version it went back to.
    const res = await reportSelf(desktopToken, {
      appVersion: '0.2.0',
      updateRecovery: { kind: 'rolled_back', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, reason: '', at: AT },
    })
    expect(res.status).toBe(200)
    expect(res.body.ok).toBe(true)
    // ⚠ The shell forgets a report only on this word: a hub that drops the field never says it.
    expect(res.body.updateRecovery).toBe('received')

    const r = await stored(desktopId)
    expect(r.kind).toBe('rolled_back')
    expect(r.version).toBe('0.2.1')
    expect(r.fallback).toBe('0.2.0')
    expect(r.failedStarts).toBe(3)
    expect(r.reason).toBeUndefined() // empty: a rollback has no "why not"
    expect(new Date(r.occurredAt).getTime()).toBe(AT * 1000)
    expect(new Date(r.reportedAt).getTime()).toBeGreaterThan(Date.now() - 60_000)
  })

  it('answers a PUT without a report without acknowledging anything', async () => {
    const { desktopToken } = await seedOrg()
    const res = await reportSelf(desktopToken, { appVersion: '0.2.0' })
    expect(res.status).toBe(200)
    expect(res.body.updateRecovery).toBeUndefined()
  })

  it('leaves a kind it does not know unstored and unacknowledged, and still takes the rest', async () => {
    // A later desktop may say something this hub has never heard of. Its whole report is not
    // refused for it (that would also drop the appVersion the minimum version is enforced on),
    // and it is not acknowledged either, so the desktop keeps it for a hub that understands it.
    const { desktopId, desktopToken } = await seedOrg()
    const res = await reportSelf(desktopToken, {
      appVersion: '0.2.2',
      updateRecovery: { kind: 'something_new', version: '0.2.2', fallback: '0.2.0' },
    })
    expect(res.status).toBe(200)
    expect(res.body.updateRecovery).toBeUndefined()
    const row = (await Desktop.findById(desktopId).lean()) as any
    expect(row.appVersion).toBe('0.2.2')
    expect(row.updateRecovery).toBeUndefined()
  })

  it('stores a crash loop with its reason, and the reason the page translates', async () => {
    const { desktopId, desktopToken } = await seedOrg()
    const res = await reportSelf(desktopToken, {
      appVersion: '0.2.1',
      updateRecovery: { kind: 'crash_loop', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, reason: 'managed', at: AT },
    })
    expect(res.body.updateRecovery).toBe('received')
    const r = await stored(desktopId)
    expect([r.kind, r.version, r.reason, r.failedStarts]).toEqual(['crash_loop', '0.2.1', 'managed', 3])
  })

  it('acknowledges a report the running version already made moot, without showing it', async () => {
    // A crash loop of 0.2.1 sent by 0.2.2: someone reinstalled. Taken, so the desktop forgets it;
    // not shown, because it no longer describes that machine.
    const { desktopId, desktopToken } = await seedOrg()
    const res = await reportSelf(desktopToken, {
      appVersion: '0.2.2',
      updateRecovery: { kind: 'crash_loop', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, reason: 'rollback_failed', at: AT },
    })
    expect(res.body.updateRecovery).toBe('received')
    expect(await stored(desktopId)).toBeUndefined()
  })

  it('keeps a rollback while the fallback runs, and drops it once a newer version reports', async () => {
    const { desktopId, desktopToken } = await seedOrg()
    await reportSelf(desktopToken, {
      appVersion: '0.2.0',
      updateRecovery: { kind: 'rolled_back', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, at: AT },
    })
    // Every later PUT /self from the fallback carries no report (the desktop has forgotten it).
    expect((await reportSelf(desktopToken, { appVersion: '0.2.0' })).status).toBe(200)
    expect((await stored(desktopId))?.kind).toBe('rolled_back')

    // 0.2.1 is refused on that machine; the next newer release is not, and it moves past the rollback.
    expect((await reportSelf(desktopToken, { appVersion: '0.2.2' })).status).toBe(200)
    expect(await stored(desktopId)).toBeUndefined()
  })

  it('drops a crash loop once the desktop runs another version', async () => {
    const { desktopId, desktopToken } = await seedOrg()
    await reportSelf(desktopToken, {
      appVersion: '0.2.1',
      updateRecovery: { kind: 'crash_loop', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, reason: 'managed', at: AT },
    })
    await reportSelf(desktopToken, { appVersion: '0.2.1' })
    expect((await stored(desktopId))?.kind).toBe('crash_loop')

    // Reinstalled by whoever manages it, at the version it came from.
    await reportSelf(desktopToken, { appVersion: '0.2.0' })
    expect(await stored(desktopId)).toBeUndefined()
  })

  it('replaces an earlier report with a later one', async () => {
    // Installed with no rollback kept, then it crash-looped: the second says more than the first.
    const { desktopId, desktopToken } = await seedOrg()
    await reportSelf(desktopToken, {
      appVersion: '0.2.1',
      updateRecovery: { kind: 'no_rollback_kept', version: '0.2.1', fallback: '0.2.0', reason: 'not_served', at: AT },
    })
    expect((await stored(desktopId))?.kind).toBe('no_rollback_kept')

    await reportSelf(desktopToken, {
      appVersion: '0.2.1',
      updateRecovery: { kind: 'crash_loop', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, reason: 'no_rollback_kept', at: AT + 60 },
    })
    const r = await stored(desktopId)
    expect([r.kind, r.reason]).toEqual(['crash_loop', 'no_rollback_kept'])
  })
})

describe('only the desktop itself reports, and only its org reads it', () => {
  const report = {
    appVersion: '0.2.0',
    updateRecovery: { kind: 'rolled_back', version: '0.2.1', fallback: '0.2.0', failedStarts: 3, at: AT },
  }

  it('refuses a user token, even an admin\'s, and stores nothing', async () => {
    const { desktopId, adminToken } = await seedOrg()
    const res = await reportSelf(adminToken, report)
    expect(res.status).toBe(401)
    expect(res.body.code).toBe('unauthenticated')
    expect(await stored(desktopId)).toBeUndefined()
  })

  it('refuses an anonymous report', async () => {
    const { desktopId } = await seedOrg()
    const res = await call('/api/desktop/v1/self', {
      method: 'PUT',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(report),
    })
    expect(res.status).toBe(401)
    expect(await stored(desktopId)).toBeUndefined()
  })

  it('shows the report on the org\'s Desktops list', async () => {
    const { orgId, desktopToken, adminToken } = await seedOrg()
    await reportSelf(desktopToken, report)
    const res = await call(`/api/org/${orgId}/desktops`, { headers: auth(adminToken) })
    expect(res.status).toBe(200)
    const [row] = ((await res.json()) as any).desktops
    expect(row.updateRecovery.kind).toBe('rolled_back')
    expect(row.updateRecovery.version).toBe('0.2.1')
    expect(row.updateRecovery.fallback).toBe('0.2.0')
    expect(row.updateRecovery.failedStarts).toBe(3)
    expect(typeof row.updateRecovery.reportedAt).toBe('string')
  })

  it('refuses another org\'s admin, and a member without admin.settings', async () => {
    const a = await seedOrg()
    const b = await seedOrg()
    await reportSelf(a.desktopToken, report)
    expect((await call(`/api/org/${a.orgId}/desktops`, { headers: auth(b.adminToken) })).status).toBe(403)
    expect((await call(`/api/org/${a.orgId}/desktops`, { headers: auth(a.memberToken) })).status).toBe(403)

    // And B's own list holds only B's desktop, which reported nothing.
    const own = ((await (await call(`/api/org/${b.orgId}/desktops`, { headers: auth(b.adminToken) })).json()) as any).desktops
    expect(own.map((d: any) => d.id)).toEqual([b.desktopId])
    expect(own[0].updateRecovery).toBeUndefined()
  })
})

describe('what a report is, and how long it stays', () => {
  const now = new Date('2026-12-03T10:00:00Z')

  it('takes only kinds, versions and reasons it can read', () => {
    expect(normalizeUpdateRecovery(undefined, now)).toBeNull()
    expect(normalizeUpdateRecovery({ kind: 'something_new', version: '0.2.1' }, now)).toBeNull()
    expect(normalizeUpdateRecovery({ kind: 'crash_loop', version: 'not-a-version' }, now)).toBeNull()
    expect(normalizeUpdateRecovery({ kind: 'crash_loop' }, now)).toBeNull()

    const r = normalizeUpdateRecovery(
      { kind: 'crash_loop', version: '0.2.1', fallback: 'garbage', failedStarts: -1, reason: 'Not A Code!', at: AT },
      now,
    )
    // What cannot be read is left out rather than stored as it came.
    expect(r).toEqual({ kind: 'crash_loop', version: '0.2.1', occurredAt: new Date(AT * 1000), reportedAt: now })
  })

  it('keeps a rollback only while something older than the refused version runs', () => {
    const rolledBack = { kind: 'rolled_back' as const, version: '0.2.1' }
    expect(updateRecoveryIsCurrent(rolledBack, '0.2.0')).toBe(true)
    expect(updateRecoveryIsCurrent(rolledBack, '0.2.1')).toBe(false) // reinstalled by hand
    expect(updateRecoveryIsCurrent(rolledBack, '0.2.2')).toBe(false)
    expect(updateRecoveryIsCurrent(rolledBack, undefined)).toBe(true) // decides nothing
  })

  it('keeps a crash loop, or a missing way back, only while that version runs', () => {
    for (const kind of ['crash_loop', 'no_rollback_kept'] as const) {
      const r = { kind, version: '0.2.1' }
      expect(updateRecoveryIsCurrent(r, '0.2.1')).toBe(true)
      expect(updateRecoveryIsCurrent(r, '0.2.0')).toBe(false)
      expect(updateRecoveryIsCurrent(r, '0.2.2')).toBe(false)
      expect(updateRecoveryIsCurrent(r, 'garbage')).toBe(true)
    }
  })
})
