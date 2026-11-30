import { Elysia, t } from 'elysia'
import { nodeRole } from 'config'
import { Org, ServerNode } from 'db/models'
import { AuthService } from '../auth/auth.service.js'
import { nodeToWire, presenceOfNodes } from 'services/biz/node/node.service'
import { trafficOf } from 'services/biz/node/node-traffic'
import { isSysAdmin } from 'services/biz/sys-admin'
import { alarmsOfNodes } from 'services/biz/node/node-alarms'
import { HomeHoldError, heldHomes, holdAfterRestore, releaseHold } from 'services/biz/home/home-hold.service'
import { postingHealth } from 'services/biz/postings/posting.service'
import { auditHealth, recordAuditEntry } from 'services/biz/audit-log.service'
import { lastIndexReport } from 'db/indexes/verify'
import { schedulerHealth } from 'services/scheduler/registry'
import { lastInvoiceNumberCheck } from 'services/biz/invoice-number-check.service'

/**
 * The sys-admin Nodes page's API (FR-20 plan step P2-3a): every master registered with global,
 * across every org, with its orgs, presence, clone alarm and last health. Read-only.
 *
 * ⚠ The gate is the same allow-list as the backup administration (\`BACKUP_SYS_ADMINS\`): LGR has no
 * platform-operator permission, and an org \`admin\` must never see another org's servers. An empty
 * list closes the page to everyone. Global only: 404 on a master.
 */

export const adminNodesController = new Elysia({ prefix: '/admin/nodes' })
  .use(AuthService)
  .onBeforeHandle(({ status }) => {
    if (nodeRole() !== 'global') return status(404, { message: 'Not found' })
  })
  .get(
    '/',
    async ({ user, query, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      const nodes = await ServerNode.find(query.includeRevoked === 'true' ? {} : { status: 'active' })
        .sort({ lastSeenAt: -1 })
        .limit(500)
        .lean()
      const ids = nodes.map((n: any) => String(n._id))
      const connected = await presenceOfNodes(ids)
      // FR-20.99/101 (P3-8): each master's alarms.
      const alarms = await alarmsOfNodes(nodes)
      const orgIds = [...new Set(nodes.flatMap((n: any) => (n.orgIds ?? []).map(String)))]
      const orgs = new Map((await Org.find({ _id: { $in: orgIds } }).select('name slug').lean()).map((o: any) => [String(o._id), { id: String(o._id), slug: o.slug, name: o.name }]))
      return {
        nodes: nodes.map((n: any) => ({
          ...nodeToWire(n),
          orgs: (n.orgIds ?? []).map((id: any) => orgs.get(String(id)) ?? { id: String(id) }),
          connected: connected.get(String(n._id)),
          cloneAlarmAt: n.cloneAlarm?.at ?? null,
          alarms: alarms.get(String(n._id)) ?? [],
        })),
      }
    },
    { isSignIn: true },
  )
  // FR-20.3 (P3-8d): the orgs lgrai.app holds, taken or derived from the record, and settling one.
  .get(
    '/held',
    async ({ user, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      return { held: await heldHomes() }
    },
    { isSignIn: true },
  )
  // The runbook's step after a disaster-recovery restore of global: every org with a server on hold.
  // GET says how many it would hold; POST holds them.
  .get(
    '/held/after-restore',
    async ({ user, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      return await holdAfterRestore({ execute: false })
    },
    { isSignIn: true },
  )
  /**
   * FR-29.17: this server's health beyond "it answers", across every org homed here: the journal entries still owed and
   * failed, and the schedulers. Counts only.
   *
   * ⚠ Not `/api/health`: that one is public, polled by desktops, says nothing and never reads the database (`api.ts`).
   * A master's own count is in its control socket's `/status` (`postings`).
   */
  .get(
    '/health',
    async ({ user, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      return {
        postings: await postingHealth(),
        // FR-29.21: audit writes that failed in this process.
        audit: auditHealth(),
        // FR-29.24/.25: the declared indexes that did not build at start, guard indexes flagged.
        indexes: lastIndexReport(),
        // #994: the last nightly check of the invoices' stored running numbers (this process's, if it ran it).
        invoiceNumbers: lastInvoiceNumberCheck(),
        schedulers: schedulerHealth().map(s => ({ name: s.name, where: s.where, state: s.state, lastOkAt: s.lastOkAt, failures: s.failures, skippedOverlap: s.skippedOverlap, skippedLease: s.skippedLease, lastError: s.lastError })),
      }
    },
    { isSignIn: true },
  )
  /**
   * FR-20.54 (AC 26): what a master sent lgrai.app, per UTC day, link level, channel and kind of message,
   * with what each kind carries (`node-traffic.ts`). One day (`?day=YYYY-MM-DD`), or the last `days` (7).
   */
  .get(
    '/:id/traffic',
    async ({ user, params, query, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      const rows = await trafficOf(params.id, query.day ? { day: query.day } : { days: query.days ? Number(query.days) : 7 })
      return { nodeId: params.id, rows }
    },
    {
      isSignIn: true,
      params: t.Object({ id: t.String({ minLength: 8, maxLength: 40 }) }),
      query: t.Object({
        day: t.Optional(t.String({ pattern: '^[0-9]{4}-[0-9]{2}-[0-9]{2}$' })),
        days: t.Optional(t.String({ pattern: '^[0-9]{1,2}$' })),
      }),
    },
  )
  .post(
    '/held/after-restore',
    async ({ user, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      return await holdAfterRestore({ execute: true })
    },
    { isSignIn: true },
  )
  // ⚠ `:id`, never `:orgId`: the org gates (the tenant guard, the home gate) are for an org's own
  // routes, and a sys-admin settles any org's hold, which is on hold, from no org of its own.
  .post(
    '/held/:id/release',
    async ({ user, params: { id: orgId }, body, status }) => {
      if (!user) return status(401, { message: 'Unauthorized' })
      if (!isSysAdmin(user)) return status(403, { message: 'This page requires a system administrator' })
      try {
        const adopt = body.adopt === true
        const home = await releaseHold(orgId, (user as any).email || String((user as any).id), { adopt })
        // FR-29.21: the settle in the org's audit, and while its home is elsewhere in global's own entries
        // (`keepOnGlobal`). Awaited, so the entry is there by the time the answer is. No operator code: a
        // sys-admin's is a code of their own org, never this one's.
        await recordAuditEntry({
          orgId, userId: String(user.id), action: adopt ? 'adopt' : 'release', module: 'admin', entityType: 'org_home', entityId: orgId,
          entityName: 'home hold', changes: { state: { from: 'hold', to: home.state }, home: { to: home.home }, epoch: { to: home.epoch } },
        }, { keepOnGlobal: true })
        return { home }
      } catch (e) {
        if (e instanceof HomeHoldError) return status(e.statusCode, { code: e.code, message: e.message })
        throw e
      }
    },
    { isSignIn: true, body: t.Object({ adopt: t.Optional(t.Boolean()) }) },
  )
