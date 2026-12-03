# Security review — 2026-09-21

Full-repo review of `lgr` @ `master`. Covers the auth layer, tenant guard, document store,
config/secret handling, OAuth, container build and dependencies.

**S-01**–**S-12**, **S-14**, **S-15** and **S-17**–**S-42** are fixed. The rest are open, ordered by
severity below.

⚠ **S-17 and S-18 were not in the original review.** S-17 was found while fixing S-04, in the same
function, and is the most serious finding in this document — an unauthenticated stranger could join
any organisation whose slug they could name. S-18 is the `/ws/fiscal-bridge` endpoint, which
authenticated nothing at all; the review covered `/api` and never looked at `/ws`, and the S-01
guard does not reach there either. S-19 is the sign-up half of S-05, which that fix did not reach.
S-20 is a second account takeover in the SAME `getOrCreateUser` S-17 hardened — an unverified
provider email was trusted to link and sign in as an existing member — found while re-reviewing that
function. S-21 is a third cross-tenant takeover, through the admin user-management routes, found while
planning the multi-org sign-in; S-22 (the session-token rules) and S-23 (OAuth sessions ignoring permission
sets) came out of the same work, and S-24 (production running without `NODE_ENV=production`) out of its
field test. All eight are written up at the end.

S-25–S-28 were found in October 2026 while specifying and building offline operation (FR-20). Each
was fixed in a private fork, deployed the same day, and published as a GitHub security advisory once
the fix had been verified on production. They are written up at the end too. S-29 and S-30 came
out of the same month: S-29 while designing FR-20's till PINs, S-30 during FR-22's review of the till
and fiscal-device screens, and S-31 while fixing #168. S-32 came a few days later, while writing
FR-27 (#529), and S-33 while handling it. S-34 turned up while closing S-33, when the rest of the
Files routes were read against the same rule. S-35 came out of re-checking the Known Issue about the
controllers that take any field, and S-36 is the rest of that Known Issue: what a save could set
inside the caller's own org. S-37 was found a day later, while building on the order conversion: the
draft invoice it answers with. S-38 came the same day, while adding the stock movements to the
contact ledger: the reports that read a ledger. S-39 followed from the same work: a stock movement's
total. S-40 was found that evening, while adding the offer: the right a conversion asks for. S-41 came
out of the field test of the ledger work: the test's own deactivated member still read with the session
it held. It was filed as a private advisory, fixed and deployed the same minute, and published the same
day. S-42 came out of checking the test copies' nightly sync against the books work: the audit lines a
copy took.

| # | Severity | Finding | Status |
|---|----------|---------|--------|
| S-01 | Critical | `isSignIn` macro dead on Elysia 1.4 — 172/366 routes answered anonymously | **Fixed** |
| S-02 | Critical | `JWT_SECRET` silently falls back to a committed default | **Fixed** |
| S-03 | High | Path traversal → arbitrary file write via upload filename | **Fixed** |
| S-04 | High | OAuth `state` generated but never verified (login CSRF) | **Fixed** |
| S-05 | High | JWT delivered in a URL query string (and, unlogged, login fixation) | Fixed 2026-09-29 |
| S-06 | High | `/auth/register` returns the activation token in its response | **Fixed 2026-10-02** |
| S-07 | Medium | CORS reflects any origin with `credentials: true` | **Fixed 2026-10-04** |
| S-08 | Medium | No rate limiting or lockout on `/auth/login`; account enumeration | **Fixed 2026-10-04** |
| S-09 | Medium | Password minimum is 6 characters | **Fixed 2026-11-09** |
| S-10 | Medium | `.dockerignore` does not exclude the secrets `.gitignore` protects | Fixed 2026-10-21 (root user: fixed 2026-10-23) |
| S-11 | Medium | Swagger served unauthenticated in production | **Fixed 2026-11-23** (#916) |
| S-12 | Medium | Raw `err.message` returned on 500 | **Fixed 2026-11-09** |
| S-13 | Low | Live credentials in a OneDrive-synced working copy | Open |
| S-14 | Low | `User.password` has no `select: false` | **Fixed 2026-11-09** (by a sweep of every route) |
| S-15 | Low | Body validation runs before the auth guard (schema disclosure) | **Fixed 2026-11-09** |
| S-16 | Info | Dependency audit: 1 transitive advisory left, not reachable (re-checked 2026-11-27: uuid overridden to 11; zod waits on upstream) | Open |
| **S-17** | **Critical** | **OAuth self-enrolment — anyone could join any org they could name** | **Fixed** |
| **S-18** | **High** | **`/ws/fiscal-bridge` authenticated nothing; a registration evicted the till's bridge** | **Fixed 2026-09-29** |
| **S-19** | **High** | **OAuth sign-up put its credential in a URL, and honoured a planted one** | **Fixed 2026-10-01** |
| **S-20** | **Critical** | **OAuth linked an existing account on an unverified provider email (nOAuth takeover); deactivated users could sign in** | **Fixed 2026-10-01** |
| **S-21** | **Critical** | **An org admin could read, rewrite and deactivate any org's users — `/org/:orgId/user/:userId` looked the user up by `_id` alone** | **Fixed 2026-10-02** |
| S-22 | Low | A stale `auth` cookie overrode the bearer token; any validly signed JWT counted as a session | **Fixed 2026-10-04** |
| S-23 | Medium | An OAuth sign-in ignored permission sets: a narrowed user got the role's full rights, own-records limits were dropped, and the fiscal operator code was missing | **Fixed 2026-10-04** |
| S-24 | High | Production ran without `NODE_ENV=production`: the S-02 secret guards never ran, desktop tokens were signed with the committed dev key, and session cookies lacked `Secure` | **Fixed 2026-10-05** (config); the image defaults to production since 2026-11-23 (#920) |
| **S-25** | **Critical** | **By-id routes in 21 controllers ignored the org: any signed-in user could read, change, delete or move another org's records** ([GHSA-mfh7-36vq-fhhp](https://github.com/gjovanov/lgr/security/advisories/GHSA-mfh7-36vq-fhhp)) | **Fixed 2026-10-23** |
| S-26 | Medium | PDF rendering served the app's working directory over HTTP on every interface while a document printed ([GHSA-76q2-87cq-2rvm](https://github.com/gjovanov/lgr/security/advisories/GHSA-76q2-87cq-2rvm)) | **Fixed 2026-10-23** |
| **S-27** | **Critical** | **The two import upload endpoints wrote a file wherever its name pointed: any signed-in user could write any file in the container, as root** ([GHSA-f2fv-8rm4-9c9x](https://github.com/gjovanov/lgr/security/advisories/GHSA-f2fv-8rm4-9c9x)) | **Fixed 2026-10-23** |
| **S-28** | **High** | **A role's permissions were enforced by the UI alone: read-only roles could write invoices, journal entries, payroll and stock through the API** ([GHSA-gg6h-4gv9-w2hx](https://github.com/gjovanov/lgr/security/advisories/GHSA-gg6h-4gv9-w2hx)) | **Fixed 2026-10-23** |
| **S-29** | **High** | **Role permissions were not enforced on reads: any member of an org could read its payroll, ledgers and audit trail through the API** ([GHSA-9h98-9jvm-p9qw](https://github.com/gjovanov/lgr/security/advisories/GHSA-9h98-9jvm-p9qw)) | **Fixed 2026-10-25** |
| **S-30** | **High** | **A fiscal device's TCP address was checked on create only, and by prefix: any user could make the server open connections to its own loopback and the cluster network** ([GHSA-5qqr-5jf7-pq2q](https://github.com/gjovanov/lgr/security/advisories/GHSA-5qqr-5jf7-pq2q)) | **Fixed 2026-10-26** |
| S-31 | Medium | `POST /doc-import/convert` confirmed a draft stock movement by id with no org check: a caller who knew the id could book another org's draft | **Fixed** (#422) |
| S-32 | Medium | Writing a permission set was open to any holder of `admin.settings`: they could change what the sets they hold grant, their own included | **Fixed** (#530) |
| S-33 | Medium | Booking, undoing or reconciling a document in the Files app asked for `admin.settings` alone: a holder could issue invoices and move stock without the write permission of what the document books | **Fixed** (#536) |
| S-34 | Low | Analysing a document in the Files app, and the diff of a stock snapshot, asked for `admin.settings` alone: a holder could read the catalog, contacts, costs and stock they are matched against without the permission that guards them | **Fixed** (#541) |
| S-35 | Medium | A body could name another org's record by id, and the views that resolve stored ids showed it | **Fixed 2026-11-11** (#641) |
| S-36 | Low | On the twelve routes that store the body as the document, a save could set the fields the server sets: a count's `completed` without its stock adjustment, an order's number or author, a backdated `createdAt` | **Fixed 2026-11-11** (#674) |
| S-37 | Low | The draft invoice an order conversion answers with carried its stored price trail, so it named a price level to a role that does not see it | **Fixed 2026-11-12** (#696) |
| S-38 | Low | The reports that read a ledger did not hold what the ledger's own page holds: a session without the purchases side or the cost figures was shown incoming documents, the bill behind a delivery and cost-derived totals | **Fixed 2026-11-12** (#704) |
| S-39 | Low | A stock movement's total, which is its lines' costs summed, was sent to a role without the cost figures, by id and on every row of the list | **Fixed 2026-11-12** (#708) |
| S-40 | Low | Converting a proforma made a draft sales invoice without asking for the right to make sales documents | **Fixed 2026-11-12** (#712) |
| **S-41** | **High** | **A member an administrator switched off kept the session they held for up to a day, and one switched off through the Users form could bring themselves back with a password reset** ([GHSA-24p6-3j68-4v2c](https://github.com/gjovanov/lgr/security/advisories/GHSA-24p6-3j68-4v2c)) | **Fixed 2026-11-12** |
| S-42 | Low | A test copy of an organization that keeps its books took the books' and payroll's lines of the audit trail, which the copy's administrators could read | **Fixed 2026-11-29** (#989) |

---

## S-01 — `isSignIn` was a no-op; 172 of 366 routes answered anonymously (Critical, **fixed**)

**Where:** `api/src/auth/auth.service.ts`, the seven `*/src/auth/app-auth.service.ts` copies.

Both auth plugins declared their guard through Elysia's 1.0 function-form macro:

```ts
.macro(({ onBeforeHandle }) => ({
  isSignIn(_value?: boolean) { onBeforeHandle(({ user, status }) => { … }) },
}))
```

`package.json` asks for `elysia: ^1.3.0`; the installed version is **1.4.29**. On 1.4 that form
is accepted and then **never invoked** — no throw, no warning, no type error. Every
`isSignIn: true` in the codebase had silently become a comment.

`isForeignOrg` could not compensate: it returns `false` for an anonymous caller by design
(`tenant-guard.ts:44`), so a tokenless request passed the tenant guard too and fell straight
through to the handler.

**Measured** against the real route table (`createApiApp()`, the same table `unified.ts` serves),
probing every route with no cookie and no `Authorization` header:

```
TOTAL 366 | 401-guarded 194 | NOT guarded 172
```

The 194 that did answer 401 did so from an explicit `if (!user)` **inside the handler** — the
check CLAUDE.md calls "load-bearing" without recording that it had become the only one. The
other 172 had nothing. Among the GET routes reaching handlers anonymously:

```
/api/org/:orgId/payroll/payslip/            /api/org/:orgId/accounting/bank-account/
/api/org/:orgId/payroll/timesheet/          /api/org/:orgId/accounting/tax-return/
/api/org/:orgId/warehouse/stock-level/      /api/org/:orgId/accounting/fiscal-year/
/api/org/:orgId/warehouse/price-list/       /api/org/:orgId/invoicing/payment-order/
…48 GET routes total, plus 124 POST/PUT/DELETE
```

Note `:orgId` is supplied by the caller, so this is not scoped to one tenant — any org's
payslips, bank accounts and tax returns, to anyone who can reach the port.

CLAUDE.md records the symptom twice ("`isSignIn` does not actually reject anonymous callers",
"verified against the running server") as a local quirk of the reports and files controllers.
It was neither local nor a quirk.

### Fix

Authentication is now **deny-by-default and unconditional**, in the same `onBeforeHandle` that
already runs the tenant guard — the shape #41 established, for the reason #41 gives: *"73 leaks
is what 'the author has to remember' produces."*

```ts
.onBeforeHandle({ as: 'scoped' }, ({ user, params, status, request, route }) => {
  if (!user && !isPublicRoute(request.method, route)) {
    return status(401, { message: 'Unauthorized' })
  }
  const orgId = (params as Record<string, string | undefined> | undefined)?.orgId
  if (isForeignOrg(user, orgId)) return status(403, { message: FOREIGN_ORG_MESSAGE })
})
```

Nothing about a route turns the check on, so nothing about a route can turn it off. The only
way out is an entry in `services/biz/public-routes.ts` — a 10-entry table, each with its
reason, one grep from any reviewer:

```
POST /api/auth/register · login · activate · logout     pre-login credential exchange
GET  /api/oauth/:provider · /api/oauth/callback/:provider · POST /api/oauth/register-oauth
GET  /api/invite/:code            the code IS the credential (the one intentional cross-org read)
GET  /api/stripe/plans            public price list
POST /api/stripe/webhook          Stripe-signed; Stripe has no session
```

Matching is on the **matched route pattern** (`/api/invite/:code`), never the request path, so
a caller-supplied parameter can never spell its way into an exemption. `isPublicRoute` fails
**closed** on anything unexpected — if Elysia stops populating `route`, the app 401s across the
board rather than opening up.

The macros were also migrated to the object form so `isSignIn: true` works again as a second
belt and as documentation of intent. `access()` was checked and has **zero call sites**, so no
permission check was silently passing.

**Verified:**

```
before: TOTAL 366 | 401-guarded 194 | NOT guarded 172
after:  TOTAL 366 | 401-guarded 286 | NOT guarded  80   ← all 80 are 422 or the 10 public routes
```

The residual 80 are body-validation 422s (see **S-15**) plus the 10 intended public routes; a
direct test proves those same routes 401 once the body validates.

New regression test `tests/src/integration/anonymous-access.flow.test.ts` — a property over the
real route table, in the shape of its `tenant-isolation` sibling, so a controller added next
year is covered the day it is mounted. Its sharpest assertion needs no database: a guarded
route never reaches Mongo, so **any 5xx means a handler ran**.

---

## S-02 — `JWT_SECRET` silently fell back to a committed default (Critical, **fixed**)

**Where:** `packages/config/src/index.ts:120`

```ts
secret: process.env.JWT_SECRET || 'lgr-dev-secret',
```

Every JWT in the system — org, role, full permission list — is signed with this. A cluster
that booted with `JWT_SECRET` unset, misspelled, or resolved to an empty string from
`lgr-secret` would come up perfectly healthy, log nothing unusual, and accept an `admin` token
for any org that anyone who has read this repository can mint. There was no startup validation
anywhere, and no observable difference until it is being exploited.

### Fix

The dev fallback survives for `bun run dev` and the test suite. In production, a missing,
default-valued, or too-short secret is a **fatal boot error** — a pod that crash-loops is a
page at 03:00; a pod serving forgeable tokens is a breach nobody is looking for.

```
dev, unset             -> BOOT  (len=14, dev fallback)
prod, unset            -> FATAL JWT_SECRET is not set. Refusing to start…
prod, empty string     -> FATAL JWT_SECRET is not set. Refusing to start…
prod, dev default      -> FATAL JWT_SECRET is set to the committed development default…
prod, too short (20)   -> FATAL JWT_SECRET is 20 characters; 32 is the minimum…
prod, good (48)        -> BOOT
```

The 32-character floor matters as much as the presence check: a short secret is brute-forceable
offline from a single captured token, needing no further access to the cluster.

> ### ⚠ Before deploying
>
> **Check `JWT_SECRET` in the prod `lgr-secret` is ≥32 characters and is not `lgr-dev-secret`,
> or this fix will crash-loop the cluster.** The local `.env` is 35 characters and passes; the
> sealed secret could not be read from here. If it needs rotating, note that **rotating
> `JWT_SECRET` invalidates every issued token** — all users are signed out at once.
> `openssl rand -base64 48`

Related, not fixed: `mongodb://ttt_admin:TtT_5uper5ecret…@localhost` is in git history at
`ba757ed:.env` (initial commit). Dev-only and `.env` is untracked now — rotate if that password
was ever reused elsewhere.

---

## S-03 — Path traversal → arbitrary file write (High, **fixed**)

**Where:** `services/src/biz/files/doc-store.service.ts`

```ts
const canonicalPath = join(dir, file.name)   // file.name is caller-controlled
await Bun.write(canonicalPath, buf)
```

`file.name` is the `filename=` of a multipart part — chosen by the caller. Browsers strip path
components before sending; `curl` and every other HTTP client do not. `join()` does not help:
normalising `..` is precisely what it is for. A part named
`../../../../app/packages/api/src/unified.ts` resolved cleanly out of the uploads tree,
as did `..\..\lgr-seal.key`.

`docDate` **was** already validated (`files-api/.../file.controller.ts:84`) — the filename was
the hole. The route is gated on `admin.settings`, but `admin` is a TENANT-scoped role: this
turned the regal-pz shop owner into write access on the host every other tenant shares.

### Fix

`services/biz/files/safe-path.ts` — import-pure, two functions, applied in two layers because
either alone has a gap:

- **`safeFileName`** sanitises at INGEST, so the value persisted on `DocFile.originalName`
  (and the `docNumber` derived from it) is already clean. Every later path is built from those
  stored values, so cleaning them once covers code not yet written.
- **`containedJoin`** asserts at every SINK, so a row written before this landed — or a path
  that forgets to sanitise — still cannot escape. It is the check that does not depend on
  anyone remembering.

All **16** path constructions in `doc-store.service.ts` now go through one or both, and `join`
is no longer imported there — so `join(` returning nothing in that file is the invariant.

Three specifics worth keeping:

- `docNumber` falls back to the raw filename when it carries no digits, and
  `resolveCompareDump` joins that into a path — so the name had to be sanitised **before**
  `parseDocMeta`, not merely before `canonicalPath`.
- `resolveDownload`'s existing separator-strip left `..` intact as a whole segment. It passed
  the one input it existed to stop.
- `safeFileName` runs **both** `win32` and `posix` basename rather than the platform's.
  `path.basename` follows the host, so the Linux server and the Windows desktop build
  disagreed about drive prefixes and backslashes — and Linux is the half that does *not*
  strip a backslash path.

Also closed: Windows device names (`CON`, `NUL`, `COM1`…), which open a device rather than a
file, and trailing-dot/space names that Windows folds together so one document silently
overwrites another.

**Tests:** `packages/tests/src/unit/safe-path.test.ts` (15) — no database, no filesystem. The
property is about strings, and a test that writes files only ever samples the inputs someone
thought of.

Still open here: the upload enforces `MAX_BATCH` (count) but not `config.upload.maxFileSize`,
and has no extension allow-list.

---

## S-04 — OAuth `state` generated but never verified (High, **fixed**)

**Where:** `services/src/biz/oauth.service.ts`, `api/src/controllers/oauth.controller.ts`

`buildAuthUrl` minted `{ orgSlug, mode, nonce: crypto.randomUUID() }`; `parseState`
base64-decoded whatever came back from the provider and `JSON.parse`d it. The nonce was never
stored, so it was never checked — `state` carried no evidence about who started the flow, and
the callback completed for anybody. An attacker obtains a `code` for their own account, induces
the victim's browser to hit the callback, and the victim is silently signed in as the attacker.

### Fix

The nonce is now minted by the **controller**, so one value can be in two places: in the
`state` (which travels through the provider) and in an httpOnly `oauth_state` cookie (which
does not). The callback requires them to match, compared in constant time, and clears the
cookie before anything else can return — single-use, so a failed attempt cannot be replayed.

⚠ `sameSite: 'lax'`, and it **cannot** be `'strict'`: the callback arrives as a top-level
navigation from the provider's domain, and a strict cookie is withheld on exactly those. Here
the stricter setting is the broken one, so it is recorded in the code rather than rediscovered.

`parseState` now reads fields individually and coerces them to strings, so a crafted state
cannot introduce keys the callback never asked for, and `orgSlug.toLowerCase()` cannot be
handed an object.

**Tests:** `oauth-hardening.flow.test.ts` — nonce round-trip, refusal to start a flow without
one, invite-code round-trip, and a hostile state asserted down to known string fields.

---

## S-05 — JWT delivered in a URL query string (High, **fixed 2026-09-29**)

**Where:** `api/src/controllers/oauth.controller.ts:91`

```ts
Response.redirect(`${config.oauth.frontendUrl}/auth/oauth-callback?token=${token}`, 302)
```

A 24-hour session token in a URL lands in browser history, in the `Referer` header of every
outbound link from that page, and in every ingress/proxy access log. Set the `auth` cookie
server-side on the redirect — `/auth/login` already does exactly this (`auth.controller.ts:53`)
— and redirect to a bare path.

**⚠ It was worse than logged.** This entry described *leakage* — history, `Referer`, access logs.
The direction nobody wrote down is that the receiving view stored **whatever** `?token=` it was
handed, unvalidated (`OAuthCallbackView.vue:25-33`), which makes it **login fixation**: an
attacker who starts their own OAuth flow and sends a victim
`https://lgrai.app/auth/oauth-callback?token=<their JWT>` signs the victim's browser into the
**attacker's** account and org. FR-14.24 gated that pattern across all eight SPA routers, and this
route is the one it had to exempt — being exempt is precisely what kept it alive.

**Fixed:** the callback now stores the claims in a one-time server-side record (`OAuthHandoff`)
and puts a random code in an **httpOnly** cookie scoped to `/api/auth`; the SPA posts an empty
body to `POST /api/auth/oauth-code/redeem`, which consumes the code and answers exactly as
`/auth/login` does. An attacker cannot set a cookie on our origin, so there is nothing left to
plant — the vector is removed rather than narrowed. The router's exemption for this route is gone,
and so is the `skip` escape hatch that implemented it. No JWT travels in a URL any more, which is
also FR-14.14's rule for the desktop client.

**Tests:** `oauth-handoff.flow.test.ts` (single use incl. two concurrent redeems, expiry, hashed
storage, claims-not-tokens at rest, one flat refusal message), `token-handoff.test.ts` (no route is
exempt), `e2e/tests/oauth.spec.ts` (a planted token signs nobody in and is stripped from the URL).

---

## S-06 — `/auth/register` returns the activation token (High, **fixed 2026-10-02**)

**Where:** `api/src/controllers/auth.controller.ts:22`, `services/biz/auth.service.ts:170`

```ts
return { message: 'Registration successful. Please check your email…', userId, activationToken }
```

Email verification exists to prove control of an address. Returning the token in the HTTP
response means the caller never needs to see the email, so the check proves nothing — anyone
can register `billing@some-customer.com` and immediately activate it. Drop `activationToken`
from the response body (keep it on the service return for tests if useful).

### Fix

**It was worse than logged, in the other direction too.** Dropping the token alone would have
locked everyone out. The email's link pointed at `/auth/activate`, a route portal-ui did not have,
so the response was the only working way to activate. And `RegisterView` never used it: the store
wrote the absent `data.token` into `lgr_token` as the string `"undefined"`, so a new registrant was
bounced to the landing page by the first 401 with an account they could not activate. All of these
ship together:

- **The response carries no code.** `register()` still returns it to its caller (tests read it);
  `POST /auth/register` no longer echoes it.
- **The link carries the code in the URL fragment**, built in one place
  (`auth.service.ts#activationUrl`): `/auth/activate#userId=…&code=…`. A fragment never reaches a
  server or an access log, and the page clears it with `history.replaceState` before posting it.
  It is deliberately not called `token`, because every SPA router treats `?token=` as a session
  handoff (FR-14.24) and would strip it first. Same shape as `/auth/desktop-redeem`.
- **portal-ui has the page:** `ActivateView`, which also asks for a new link when one is missing or
  dead. The register screen now says "check your email" instead of storing a token it never got.
  The sign-in page links to the page for a lost email.
- **`POST /auth/activate/resend {email}`**, so an expired link is recoverable. Prod runs a 5-minute
  TTL (`ACTIVATION_TOKEN_TTL_MINUTES` in the `lgr-config` ConfigMap), and the response is no longer
  a fallback. The endpoint:
  - answers identically for pending, active, deactivated and unknown addresses;
  - mails only accounts that are inactive and were never deactivated by an admin;
  - applies a 60 s cooldown while the last link is still valid.
- **An account an admin deactivated cannot be revived by the code mailed before**: `/activate`
  refuses it with the same message as a bad code.
- **With no SendGrid key** the link is logged for local use, never in production. The template now
  escapes the name and org it interpolates.

**Tests:** `registration-activation.flow.test.ts` covers:
- the response has no code, anywhere;
- the link is in the fragment, with no query and no `token=`;
- a wrong code and an expired code are both refused;
- resend answers identically for pending and unknown addresses, replaces an expired code with one
  that activates exactly once, mints nothing for an active account, is throttled, and never reaches
  an admin-deactivated account, whose old code is refused too.

`e2e/tests/auth.spec.ts` covers the page: a bad link and fragment clearing, the resend answer, and
the link from the sign-in page.

---

## S-07 — CORS reflects any origin with credentials (Medium, **fixed 2026-10-04**)

**Where:** `api/src/unified.ts:42` — `cors({ origin: true, credentials: true })`

Echoes back whatever `Origin` the caller sends, with credentials allowed. Today
`sameSite: 'lax'` on the auth cookie is what actually prevents exploitation; the day someone
needs a cross-site embed and flips that to `'none'`, every site on the internet can make
authenticated calls as a logged-in user. Pin to the known frontend origins
(`config.oauth.frontendUrl` and the dev ports).

### Fix

`api/src/cors.ts#corsPlugin()` answers only:
- **The configured frontend and app URLs** (`OAUTH_FRONTEND_URL`, `APP_URL`), normalised to
  origins.
- **`CORS_ORIGINS`**, a comma-separated list for a deliberate extra. A malformed entry is skipped,
  never widened into a wildcard.
- **The per-app Vite dev ports, outside production only.** That is `localhost` / `127.0.0.1` on
  4000, 4001 and every `APP_REGISTRY` dev port, because a domain SPA on :4021 calls the unified API
  on :4001 directly for `/auth/me`. Never in production: a page anyone runs on those ports must not
  reach lgrai.app with a user's credentials.

In production every SPA is served from the API's own origin, so the browser never sends a
cross-origin request and nothing legitimate changes.

⚠ CORS is not an access control. A refused origin's request still reaches the server; the browser
only withholds the response. The auth guards decide who may do what.

**Tests:** `auth-precedence.flow.test.ts` checks that an arbitrary origin is not reflected, that the
app's own origin is (with credentials), and that a dev port is outside production. The plugin is
mounted around `createApiApp()` in the test, because `unified.ts`, not the route table, applies it.

---

## S-08 — No rate limiting or lockout on login; account enumeration (Medium, **fixed 2026-10-04**)

**Where:** `auth.controller.ts:44`, `services/biz/auth.service.ts:186-193`

Nothing caps password attempts anywhere in the app. `login()` also distinguishes
`'Organization not found'` / `'Invalid credentials'` / `'Account is disabled'`, enumerating
valid orgs and accounts. Add a failed-attempt counter on `User` with backoff; collapse the
first three errors into one message.

### Fix

**Nothing is said before the password is proven.** `login()` (`auth.service.ts`):
- **One answer without the password.** A missing org, a missing user, a wrong password and an
  OAuth-only account all get `401 {message: 'Invalid credentials', code: 'invalid_credentials'}`.
  `'Please login with your OAuth provider'` was a fourth enumerator the entry did not list.
- **One argon2 verify on every path.** With no real hash to check, it verifies against a decoy
  hashed with the runtime's own defaults. The old early returns let response time alone reveal
  which usernames existed.
- **Account state only after the password verifies.** `'Account is disabled'` (deactivated by an
  admin) and the new `'Account not activated…'` (S-06's pending registration) are said only to
  someone who has just proven the password.

**A throttle, but not a counter on `User`.** A per-user counter cannot see a password spray across
many accounts, and it hands anyone who can name an account a way to lock its owner out. Three
counters live in a global `login_throttles` collection (no `orgId`, so backups skip it; rows expire
a day after the last write), in `services/biz/login-throttle.service.ts`:

| Key | Limit | Catches |
|---|---|---|
| `pair:<ip>\|<account>` | 5 failures | a guesser at one address. It locks only that address out of that account, so the owner elsewhere still signs in |
| `acct:<account>` | 30 failures | one account guessed from many addresses |
| `ip:<ip>` | 100 failures | one address spraying many accounts |

- Each limit is per 15-minute window, followed by a 15-minute lock; all are configurable
  (`LOGIN_THROTTLE_*`).
- **Only failures count**, so a till, an import script or the e2e suite signing in all day never
  trips it. A success clears that account's counters, but not the address's.
- A locked caller gets `429 {code: 'too_many_attempts', retryAfterSeconds}` with `Retry-After`,
  **before** any argon2 work.
- The counters are in Mongo, not memory, because prod runs more than one pod.
- Each update is one atomic pipeline `updateOne`, with a retry on a first-insert race.
- A throttle that can't be read fails open.

**The address is the one our proxy saw.** lgrai.app reaches the pod only through the mars nginx,
which sets `X-Real-IP $remote_addr` (replacing the client's) and appends to `X-Forwarded-For`. The
new `api/src/auth/client-ip.ts` reads `X-Real-IP`, then the LAST `X-Forwarded-For` hop.
Trusting the first hop, which the client writes, would let anyone choose whose address a failure is
charged to, and lock that person out. `desktop-v1.controller.ts` had exactly that copy; it now uses
the shared helper.

**Tests:**
- `login-throttle.flow.test.ts` (over HTTP) covers:
  - the pair lock, which still refuses once the guesser has the password;
  - the owner at another address still signing in;
  - the account-wide lock and the per-address spray lock;
  - successes never counting;
  - a spoofed first `X-Forwarded-For` hop not being charged;
  - a correct password on a pending account not counting;
  - four kinds of refusal getting byte-identical answers.
- `auth.flow.test.ts` covers the generic answer for a missing org, the two post-password messages,
  and the silence without the password.

`.env.test` sets `LOGIN_THROTTLE_ENABLED=false`, because suites fail logins on purpose.

---

## S-09 — Password minimum is 6 characters (Medium, **fixed 2026-11-09**)

**Where:** `auth.controller.ts:36` — `password: t.String({ minLength: 6 })`

No composition rule and no breach check, on a system holding payroll and fiscal records.
Raise to 12. Hashing itself is fine (`Bun.password.hash`, bcrypt).

### Fix

A password change and a reset have asked for 12 since the multi-org work, and so has a server's
local password (FR-20). Three routes still took 6: sign-up (`POST /auth/register`) and an admin
creating or changing a user (`POST` and `PUT /org/:orgId/user`), so a password could go in that no
change would ever accept again. All three take 12 to 256 now. The sign-up and Users forms say so
before sending ("At least 12 characters."). A password already set keeps working: the rule applies
when one is set.

`integration/password-minimum.flow.test.ts` holds it over the real route table. A body field named
like a password either sets one, and asks for at least 12, or proves one and is listed with why:
sign-in, the current password before a change, a PIN's setup, a fiscal device's operator password.

Not done: a composition rule (length is the rule) and a check against breached-password lists.

---

## S-10 — `.dockerignore` does not exclude the secrets `.gitignore` protects (Medium, fixed 2026-10-21)

**Where:** `Dockerfile:2` (`COPY . /app`), `.dockerignore`

`.dockerignore` excludes `.env*` but **not** `lgr-seal.key`, `*.seal.key`, `.secrets/`,
`*.xlsx`, `*.csv`, or `ap_*.json` — all of which `.gitignore` protects at length, and for
reasons it spells out:

> the PRIVATE half of the backup seal key … the half that can OPEN a sealed bundle, and a
> bundle carries every collection in an organisation

The build runs in `mars:~/lgr`, a working checkout. If the seal key or
`.secrets/google-oauth-client.json` is present there, it is baked into the image and pushed to
`registry.roomler.ai`. Mirror the `.gitignore` secret block into `.dockerignore`.

Also worth confirming the runtime stage does not run as root — the `apt-get` layer needs root
and no `USER` directive follows it.

**Fixed 2026-10-21:** `.dockerignore` now covers everything `.gitignore` keeps out of git (secrets,
the seal key, business-data exports, `uploads/`), with `**/` so a nested copy is excluded too, plus
the build output and local tooling. Measured on a working copy: the build context went from 6.79 GB /
22,148 files to 11.7 MB / 1,345, and the only secret-shaped file left in it is `.env.example`.
⚠ An image built BEFORE this from a checkout that held any of these files carries them: check the
images in the registry and rotate whatever they held.

**Root user fixed 2026-10-23:** the runtime runs as the base image's `bun` user (uid 1000), on a
read-only root filesystem, with no capabilities and no privilege escalation. An init container hands
the uploads volume (a hostPath) to uid 1000. Proven in a probe pod on the cluster before it shipped:
writes to the code and `/etc` were refused (`EROFS`), and a PDF rendered with Chrome's sandbox on.

---

## S-11 — Swagger served unauthenticated in production (Medium, **fixed 2026-11-23**)

**Where:** `unified.ts:74` — full route inventory and body schemas for every module, free to
anyone who can reach the port. Gate on `NODE_ENV !== 'production'`.

**What was still served:** on lgrai.app, `/swagger` (Scalar's page) and `/swagger/json` (the OpenAPI
document): every route of the table with its body schema, to a caller with no credential. S-15 had
stopped the routes themselves from describing their schemas to such a caller; this document still
described them all. A master served neither since FR-20 P0b-9 (#195), because the page loads its
viewer from a CDN and a master serves no third-party script (AC 66). #49's comments recorded global's
as kept on purpose.

- **Who read it:** nothing in the repository. No test but the two-node AC 66 cell, no script, code
  generator, Postman collection, desktop shell, health check or deploy smoke fetches it (the smoke asks
  for `/`, `/app-hub` and an unknown API route; health is `/api/health`). Whether a person or an outside
  integrator opens lgrai.app's `/swagger` is not known from here.

### Fix

`api/src/api-docs.ts` decides who is served the docs, and `unified.ts` mounts what it returns:

- **A master: never**, as before (AC 66). `SWAGGER_ENABLED` does not change that.
- **Global in production: only when an operator asks**, with `SWAGGER_ENABLED=true` (or `1`).
- **Global anywhere else** (`bun run dev`, the tests): served, as before. `SWAGGER_ENABLED=false` (or
  `0`) turns it off there too.
- Any other value of `SWAGGER_ENABLED` is ignored, so a typo falls back to the environment's default,
  which in production is off.
- Off, `/swagger` and `/swagger/json` get what any unknown page gets: the web app's shell (200), whose
  router shows its own "not found", and a 404 where no web app is served. Neither carries the document.

**"Production" is `NODE_ENV=production`.** It is the signal every production-only guard already
reads: `requiredSecret` (S-02), the CORS allow-list's dev origins (S-07), the `Secure` cookies. Global
sets it in `lgr-config` (S-24). The supervisor sets it on every master after the operator's settings,
so `config/api.env` cannot override it (`packages/server/src/config.rs`). A server package keeps it a
run-time read (`serverBuildOptions`). `LGR_SERVER_IMAGE` was not used: it names a master's container
image, and a master serves no docs anyway. A host name was not used either, since feature code reads
the role from `nodeRole()`, never from a host. ⚠ A global started without `NODE_ENV=production` serves
the docs, just as it skips the secret guards. S-24's "`ENV NODE_ENV=production` in the Dockerfile" is
still the fix for that case. **Done 2026-11-23 (#920):** the image's runtime stage sets it, so such a
global now has to opt out of production by setting `NODE_ENV` itself (see S-24).

**Why a flag and not "system administrators only":** a sys-admin check would have to admit a browser's
page load by its session cookie, under the same-site and `__Host-` rules of the auth plugins (S-22,
FR-20.72), for a page that nothing in LGR uses. A flag an operator sets for the time they need the
document is the smaller change, and it needs no code to undo.

⚠ **If lgrai.app's docs are wanted after all**, set `SWAGGER_ENABLED: "true"` in `lgr-config`
(lgr-deploy) and restart the pod. No image change is needed.

**Tests:** `integration/api-docs.flow.test.ts` (7) mounts the plugin as `unified.ts` does, behind the
real error handler. Production with no flag, with a value that is not an opt-in, and with an opt-out
serves neither path (the shell, or 404 without one). `true`/`1` serves both, and the document lists the
app's routes. Development, the tests and an unset `NODE_ENV` serve them. A master serves neither,
whatever the flags say. With the old mount (Swagger on every global), the production cases fail. The
two-node cell (both nodes run with `NODE_ENV=production`) now asserts that neither node serves
`/swagger` or `/swagger/json`, with the master given `SWAGGER_ENABLED=true`.

---

## S-12 — Raw `err.message` returned on 500 (Medium, **fixed 2026-11-09**)

**Where:** `unified.ts:72` — `return { message: err.message || 'Internal server error' }`

Leaks Mongoose validation internals and occasionally filesystem paths. Log the detail with a
correlation id; return the id and a generic string.

### Fix

The line had moved, unchanged, to `api/src/spa-fallback.ts#spaErrorHandler`. A 500 now
says only what `api/src/lib/server-error.ts` lets through:

- **Every 500 carries a `ref`** (ten hex characters). The log line has the same `ref`, the method,
  the path without its query string, and the whole error. Before, it had the error alone, so a
  person's report could not be matched to a request.
- **The machinery's errors say only "Internal server error (ref …)":** the JavaScript runtime's
  (`TypeError` and kin), Mongoose's and the driver's (`CastError`, `Mongo*`, `BSON*`), the operating
  system's (`errno`/`syscall`, or a code such as `ENOENT` or `ECONNREFUSED`), anything thrown that
  is not an `Error`, and any message quoting a path on the server.
- **Two are still said plainly, because a person can act on them.** A schema rejection names the
  fields and why (`Not saved: "billingAddress.postalCode" is required`), never the model, the cast
  or the values. A duplicate key names the fields (`Not saved: another record already has the same
  "sku"`), never the database, collection, index or values.
- **The server's own words pass unchanged.** About 260 `throw new Error('…')` in the services reach
  the caller this way, and the UI shows them in its snackbar. That is why the rule is a deny-list:
  an allow-list would turn every message that did not opt in into a reference number.
- A body the server cannot parse (`{bad json`) is a 400. It was a 500.
- The goods receipt with product updates (`POST /warehouse/movement/with-update`) answered its own
  500s with the raw message and logged nothing. It hands them to the same handler now.

Nothing else changes status: a 500 is still a 500, so the UI shows it as before.

**Tests:** `unit/server-error.test.ts` (the rule, on real Mongoose errors) and
`integration/server-error.flow.test.ts` (the real handler), including a goods receipt booked twice
under one number, which used to answer with the driver's `E11000 duplicate key error collection: …
index: …`. All six cases of the second file fail on the previous handler.

---

## S-13 — Live credentials in a OneDrive-synced working copy (Low, open)

The working copy is `C:\Users\atana\OneDrive\Desktop\Projects\lgr`. `.env` holds a populated
`JWT_SECRET`, `SENDGRID_API_KEY`, `GOOGLE_CLIENT_SECRET` and `BACKUP_GOOGLE_DRIVE_REFRESH_TOKEN`
— the token `config/index.ts` describes as able to **delete the off-site backups** — and
`lgr-seal.key` sits beside them.

All correctly gitignored. All continuously uploaded to Microsoft's cloud and synced to every
device signed into that account, which is a copy of the backup-deletion credential and the
bundle-opening key in a place neither threat model accounts for. Move the checkout outside
OneDrive, or relocate `.env` and the seal key.

---

## S-14 — `User.password` has no `select: false` (Low, **fixed 2026-11-09**, by a sweep)

FR-11.3 patched the one endpoint that was leaking bcrypt hashes (`GET /org/:orgId/user`) with an
explicit projection, but the model-level default is still "include the hash", so the next
handler that forgets a projection leaks again. `config.backup.emailAttachBundle`'s comment
already names this as the reason that flag defaults off.

### Fix

The property is measured, not assumed: `integration/no-secrets-in-responses.flow.test.ts`.

- Every model whose schema has a secret-looking field gets a marker in that field: a password, a
  credential verifier, a token or the hash of one, an OAuth link's provider tokens, the org's
  cloud-storage token slots. That covers the org's own row, the signed-in admin's user row, and one
  probe document per collection under the id every by-id route is then asked for.
- Every route of the real table (GET, POST, PUT, PATCH) is called as that org's admin. No answer may
  carry a marker, or anything shaped like a password hash. A controller mounted later is covered
  the day it appears, as in `anonymous-access` and `tenant-isolation`.
- It found one: the three `/org/:orgId/user` routes answered with each OAuth link's `accessToken`
  and `refreshToken`. Latent: sign-in stores only the provider and its id, and production held none
  on 2026-11-09 (a count; nothing was read). They are projected out with the hash
  (`services/dao/user.dao.ts#USER_PUBLIC_PROJECTION`, `publicUser`).

`User.password` itself is still not `select: false`, on purpose. Backups read every model through
Mongoose (`backup-bundle.service.ts`), and so do org moves and FR-20's replication. A hash that
silently drops out of those locks people out after a restore. `Identity.password`, the one sign-in
uses for every linked person, has been `select: false` since the multi-org work.

What the sweep cannot see: a route that needs a valid body or particular query parameters before it
answers with data. User creation, the one such route that returns a user, has its own case.

---

## S-15 — Body validation runs before the auth guard (Low, **fixed 2026-11-09**)

Elysia runs schema validation before `beforeHandle`, so ~74 POST/PUT routes answer **422 with
the full expected schema** to a caller holding no token. Not a bypass — the handler is never
reached, and those routes 401 once the body validates (asserted in
`anonymous-access.flow.test.ts`) — but it discloses the API shape to anonymous callers and
muddies the 401 signal. Worth moving the auth check to `onRequest` if that ordering matters.

### Fix

The four auth plugins (`AuthService`, `AppAuthService`, `DesktopAuth`, `NodeAuth`) refuse a request
without a valid credential in their **transform** hook as well, which Elysia runs before validation.
S-28's permission check already ran there, for the same reason. The `beforeHandle` checks stay as a
second belt. A signed-in caller sees no change, and an anonymous one gets the 401 it used to get only
for a valid body.

`anonymous-access.flow.test.ts` now asserts 401, and only 401, on every non-public route; it accepted
422 before. Its probe route shows an invalid body and a valid one refused alike. With only the two
user plugins changed, nine desktop and server routes still answered 422; the machine-credential
plugins got the same hook.

---

## S-16 — Dependency audit (Info)

`bun audit` reports **2**, not the 4 in CLAUDE.md's Known Issues (that entry is stale):

- `js-yaml` — high, CPU exhaustion on merge keys, transitive via `md-to-pdf`
- `uuid` — moderate, missing buffer bounds check, transitive via `exceljs`

Neither is reachable from untrusted input in this codebase: no user-supplied YAML reaches
`md-to-pdf`, and `exceljs`'s uuid use is internal. No action needed beyond refreshing the
Known Issues entry.

**Re-checked 2026-11-10.** `bun audit` reported 8, none reachable. `js-yaml` had left the tree.

- **Upgraded.** `vue-i18n` 9.14.5 → 11.4.18 (GHSA-83rm-6c8r-g728, high; GHSA-8rc2-428q-7ww3, low).
  Both need `escapeParameter`, which LGR never enables, and LGR renders no message as HTML: there
  is no `v-html` or `innerHTML` in any UI. 9.x has reached end of life and gets no fix. Every
  message of the catalogs (the web's and the desktop shell's, four languages, with Vuetify's own)
  was rendered through both versions as each is served, plain, with named and list arguments and
  with plural counts: the same text in all 74,236 renderings. `follow-redirects` 1.16.1 → 1.16.2
  (GHSA-mrwp-f3q8-3g9p, high), reached only through axios's Node adapter, which the browser bundle
  does not use, and the test server's binary download.
- **Left, unreachable.** `zod` 3.25.76 (GHSA-mrhx-c7xc-m3w5, high: memory exhaustion validating an
  oversized array) through `chromium-bidi`, puppeteer's WebDriver BiDi transport (the PDF renderer
  drives Chrome over CDP), and `@scalar/types`, which validates the API reference's own
  configuration. LGR validates requests with TypeBox. `uuid` 8.3.2 (GHSA-w5hq-g745-h8pq, moderate)
  through `exceljs`, which calls only `v4()`; the flaw is in `v3`/`v5`/`v6` given a buffer. Both
  fixes are a major the parents do not accept yet.

**Re-checked 2026-11-27.** `bun audit` reported 2: uuid and zod. It now reports 1, zod.

- **uuid: fixed by an override.** The root `package.json` has `"overrides": { "uuid": "^11.1.1" }`,
  so `exceljs` gets uuid 11.1.1 in place of 8.3.2 (GHSA-w5hq-g745-h8pq).
  - exceljs 4.4.0 asks for `^8.3.0`, but it uses uuid in one place:
    `lib/xlsx/xform/sheet/cf-ext/cf-rule-ext-xform.js` does `const {v4: uuidv4} = require('uuid')`.
    That id is written only for a conditional-formatting rule with an x14 extension (a data bar, an
    icon set), and LGR writes no conditional formatting.
  - uuid 11 still ships CommonJS (`exports["."].node.require` is `./dist/cjs/index.js`) and still
    exports `v4`. The browser build of exceljs (`dist/exceljs.min.js`) bundles its own copy, but no
    LGR bundle uses it.
  - Checked under Bun and under Node: exceljs resolves uuid 11.1.1, and a workbook with a data bar is
    written with an `<x14:id>` from `uuidv4()` and reads back. `unit/order-sheet-export.test.ts`,
    which writes an xlsx and reads it back, passes.
- **zod 3.25.76 (GHSA-mrhx-c7xc-m3w5, high): left, not reachable.** zod 4 is the fix, and both parents
  import the v3 API, so a global override is not an option. LGR imports zod nowhere; it validates
  requests with TypeBox.
  - **Through `chromium-bidi` (puppeteer).** It is never loaded. `puppeteer-core` imports
    `chromium-bidi` in one file, `bidi/BidiOverCdp.js`, and `BrowserLauncher` loads that file
    (a dynamic `import('../bidi/bidi.js')`) only when `protocol === 'webDriverBiDi'`. That is the
    default for Firefox only.
    - The renderer (`reporting/src/pdf/base.pdf.ts#launchBrowser`) launches Chrome with no
      `protocol`, so CDP. `PUPPETEER_BROWSER` is set nowhere, and puppeteer reads no protocol from
      the environment.
    - Were it loaded, it would parse the messages between puppeteer and the headless Chrome LGR
      started itself, never a request.
    - A fix is in reach. puppeteer 25.14.0 and later (latest 25.19.0) pin `chromium-bidi`
      157.0.8090-0, which needs zod `^4.6.5`. It is not taken here. The bump changes the Chrome
      every node prints with (`packages/server/pdf-browser.lock.json`, now 151.0.7922.77): that means
      `fetch-pdf-browser.ts --update-lock` with its four digests reviewed, a new image layer, and
      the PDF layouts checked again. On its own it would not clear the advisory, because the path
      below stays. It belongs with the next puppeteer bump.
  - **Through `@elysiajs/swagger` → `@scalar/themes` → `@scalar/types`.** zod is loaded, but nothing
    hands it a request. `@scalar/themes` imports `migrateThemeVariables` from
    `@scalar/types/api-reference`, and that module defines zod schemas when it loads. The plugin's only
    parse is `JSON.parse` of its own options. It takes a CSS string from `@scalar/themes` and
    `JSON.stringify`s its own configuration into the page. Scalar's viewer runs in the reader's
    browser, from a CDN.
    - The routes are mounted only where `api-docs.ts#apiDocsServed` says so (S-11, #916). A master
      never mounts them. Global under `NODE_ENV=production` mounts them only with
      `SWAGGER_ENABLED=true`.
    - No bump is in reach. `@elysiajs/swagger` 1.3.1 (June 2025) is its last release, and its
      `@scalar/themes ^0.9.52` stops at 0.9.86, which pins `@scalar/types` 0.1.7 (zod `^3.23.8`).
      `@scalar/types` 0.33 is on zod 4, but no 0.9 theme takes it. The successor plugin,
      `@elysiajs/openapi` (1.4.x, no dependencies), is a change to `api-docs.ts`, not a dependency
      bump.

---

## Suggested order for the rest

**S-09** (S-10 was fixed on 2026-10-21, and its root-user note on 2026-10-23; S-07 and S-08 on 2026-10-04).

*(S-06 was fixed on 2026-10-02. Like S-05, it was not the one-line change the entry suggested:
the response was the only working way to activate, so removing it needed the activation page and a
resend path to ship with it.)*

*(S-05 was fixed on 2026-09-29. It turned out not to be small: the entry logged only the leakage
side, and the fixation side needed the handoff to be redesigned rather than the redirect tidied.)*
---

## S-17 — OAuth self-enrolment into any organisation (Critical, **fixed**)

> Not in the original review. Found while fixing S-04, in the same function.

**Where:** `services/src/biz/oauth.service.ts#getOrCreateUser`

```ts
const org  = await Org.findOne({ slug: orgSlug.toLowerCase() })
let   user = await User.findOne({ email: info.email, orgId: org._id })
if (!user) { user = await User.create({ …, role: 'member', isActive: true, … }) }
```

`orgSlug` arrives from the `org_slug` query parameter by way of the OAuth `state`. It is the
caller's choice, never a fact about them. So the entire attack was:

```
GET /api/oauth/google?org_slug=<any org slug>
  → sign in with any personal Google account
  → active `member` of that organisation
```

with `accounting.read`, `inventory.read`, `invoicing.read`, `payroll.read` and `reports.read`
— the payslips included. No invite, no approval, nothing for the target org to notice. Any of
the five providers works.

It also made the #41 tenant guard irrelevant on this path: the attacker ends up holding a
legitimate JWT for the victim's org, so there is no boundary left to cross.

**Proven** before the fix, against a seeded org:

```
  isNew       : true
  org         : 6ab26151f5d24e4cf5c12609 === victim org ✓
  role        : member
  isActive    : true
  permissions : accounting.read, inventory.read, invoicing.read, payroll.read, reports.read
```

⚠ **Fixing S-04 does not close this, which is why they are separate findings.** The state check
proves the browser finishing the flow is the one that started it — and here it is: the
attacker's own, with a nonce that matches perfectly. Self-enrolment is an *authorisation*
hole and needs an authorisation answer.

### Fix

Membership must now pre-exist, or be granted by an **invite** — the same object `register()`
already requires for joining an org with a password, carrying the same `targetEmail` pin,
expiry and use count. An OAuth identity is proof of an email. It was never proof of belonging
anywhere.

- Existing member signs in → unchanged.
- `mode=register` (new org) → unchanged.
- Stranger with no invite → refused, told to ask an administrator.
- Stranger with a valid invite → admitted **with the invite's role**, not a hardcoded `member`.
- Invite for a different org, or pinned to a different email → refused. The invite decides the
  org, not the URL; honouring `org_slug` alongside an invite for elsewhere would restore the
  hole with one extra step.
- The invite is consumed with `incrementUseCount` **before** the user is created, so two
  simultaneous callbacks cannot both pass `validate()` on a single-use invite.

**UI:** `RegisterView`'s OAuth buttons now pass `invite_code` + `org_slug` when the page was
opened from an invite link. Without that, closing the hole would have left invited users whose
only identity is a Google account with no way in — the insecure path was also the only path.

**Tests:** `oauth-hardening.flow.test.ts` — refusal without an invite, existing member still
signs in, invited stranger admitted with the invite's role, wrong-org invite, wrong-email
invite, bad code, and a single-use invite refusing a second person.

⚠ **Ops:** anyone who joined an org via OAuth before this landed already has an account, and
this change does not remove it. Worth auditing: users with `oauthProviders` set, no password,
and no matching invite.


---

## S-18 — `/ws/fiscal-bridge` authenticated nothing (High, **fixed 2026-09-29**)

> Not in the original review — the WebSocket surface was not covered by it. Found while planning
> FR-14, recorded as FR-14.25, and fixed as its own chunk.

**Where:** `api/src/websocket/fiscal-bridge.ts`, mounted at `unified.ts:103`.

```ts
case 'fiscal:bridge:register': {
  const { deviceNumber, orgId, warehouseId } = msg
  // …no credential of any kind…
  if (bridgeConnections.has(deviceNumber)) {   // and a new registration EVICTED the old bridge
```

Three problems in one handler:

1. **No authentication at all.** A registration named `{deviceNumber, orgId}` and was believed.
   The device number is **printed on every fiscal receipt**, so it is public knowledge, and the org
   id is in every URL the customer's own browser shows.
2. **A new registration silently evicted the till's bridge.** So the above was not merely a spoof —
   it was "take a named shop's printer offline from anywhere", repeatable, with the cashier seeing
   only that printing stopped working.
3. **Bridges were keyed by `deviceNumber` alone**, without the org, so two tenants using the same
   device number shared one slot: registering in org A unregistered org B's printer.

⚠ The upgrade is reached **outside** `createApiApp()`, so the S-01 guard never applied to it and
`anonymous-access.flow.test.ts` never probed it. A route table that covers `/api` says nothing
about `/ws`.

### Fix

- The register message **carries the user's JWT**, verified with the same plugin and secret the
  routes use (`api/src/auth/verify-token.ts`), and the caller must hold **`pos.write`** in
  the device's own org. The **org is taken from the token**, never from the message; a message
  naming a different one is refused rather than ignored.
- The **upgrade stays tokenless on purpose** — a credential in a URL lands in ingress and proxy
  logs, which is S-05's lesson — so the credential is the first message, and a socket that has not
  authenticated within **10 s is closed**. Until it authenticates, `register` is the only message
  it may send.
- Bridges are keyed by **`(orgId, deviceNumber)`**.
- **No silent eviction.** A second opener is refused with `code: 'bridge_in_use'`, naming the
  holder. Only an `admin.settings` holder **asking for it explicitly** (`takeover: true`) may take
  over; the evicted bridge is told who took it, and the handover is audit-logged.
- A **desktop-audience token is refused**, not treated as a user token. FR-14.26 gives the native
  bridge its own branch, checked against the `Desktop` row.

**Tests:** `fiscal-bridge-auth.flow.test.ts` (21) drives the exported handlers with a stand-in
socket — no token, garbage token, wrong-secret token, missing permission, cross-org, org mismatch,
two orgs sharing a device number, the 10-second deadline, second-opener refusal, idempotent
re-register, takeover refused without the flag and without admin, takeover accepted with both, and
the audit entry. `fiscal-bridge-eltrade.flow.test.ts` adds two cases **over a real socket**: an
unauthenticated registration is refused, and a second opener does not evict the till that is
printing.

---

## S-19 — OAuth sign-up put its credential in a URL, and honoured a planted one (High, **fixed 2026-10-01**)

> Not in the original review. S-05's fix (`911d7ec`) noted it and left it: "it is not a sign-in,
> but it is the same shape and deserves its own look". It is a sign-in, the victim's, into an
> account the attacker owns.

**Where:** `api/src/controllers/oauth.controller.ts:131` (the callback in `mode=register`),
`POST /api/oauth/register-oauth` (same file, `:175`), `web/src/modules/portal/views/auth/RegisterView.vue:105`.

```ts
const pendingToken = await jwt.sign({ type: 'oauth_pending', email, name, provider, providerId, avatarUrl })
return Response.redirect(`${config.oauth.frontendUrl}/auth/register?oauth_token=${pendingToken}`, 302)
```

The register view decoded `?oauth_token=` for its prefill and posted it back to
`POST /api/oauth/register-oauth`, which checked the signature and created an org and an **admin**
account for whatever identity the token named. Both of S-05's halves, on the sign-up side:

- **Leakage.** The token is signed with the session secret and carries **no `exp`**, so it never
  expires. It sat in the address bar, the history, the access log, `Referer`, and any analytics
  that record the page address. FR-14.24 does not strip it: that gate knows `token` and `org`,
  not `oauth_token`.
- **Fixation, which is the direction that matters.** An attacker starts a sign-up with their own
  Google account, stops at `…/auth/register?oauth_token=<their token>`, and sends a victim that
  link. The victim sees a register form with the name and email filled in and read-only, types
  their company's name, and submits. The new org's admin account is linked to the **attacker's**
  provider identity, so the attacker signs in to it with their own Google account and holds admin
  over everything the victim puts into it. The prefilled address is the only tell, and the
  attacker chooses it.

**Proven** before the fix, against master `474e7e0`, through the real route table and the real
callback with Google faked at `fetch`: `oauth-register-url-token.flow.test.ts`, 3 of 3 failing.
The register-mode callback redirected with `oauth_token=<JWT>` in the URL. A pending token taken
from the URL was honoured (200, with the org and the admin user created on the attacker's
identity). `POST /api/oauth/register-oauth` was on the public-route table.

### Fix

S-05's handoff, applied to the sign-up:

- The callback stores the provider identity in a one-time record, `OAuthPendingRegistration`: the
  code as a **SHA-256 hash**, the claims (never a token), an explicit `expiresAt` (30 min),
  `usedAt`, and a TTL index as a floor rather than the check. The code goes in an **httpOnly**
  `oauth_pending` cookie, `SameSite=Lax`, with **path `/api/oauth/pending`**, so only the two
  sign-up endpoints ever receive it. The redirect is `/auth/register?oauth=1`, and the flag is a
  hint, not a credential.
  - ⚠ **Superseded by FR-20.72 (plan step P0a-8):** the cookie is now `__Host-oauth_pending`,
    which no subdomain of lgrai.app can plant or overwrite. The prefix requires `Path=/`, so the
    narrow path is gone. A `Sec-Fetch-Site: same-site` request never presents the code, which is
    what the narrow path used to give.
- `GET /api/oauth/pending` returns the prefill: provider, email and name. The provider id stays on
  the server. Reading does not use the code, so the form can be reloaded.
- `POST /api/oauth/pending/register` completes the sign-up. The body says **what** to create (org
  name, slug, username), and the record the cookie names says **who for**. The code is claimed by
  a conditional update, so exactly one of two simultaneous submissions proceeds. A sign-up that
  fails (a taken slug) releases it, so the corrected form can be resubmitted. The session cookie
  is set as the sign-in handoff sets it: `secure` in production, `sameSite: 'lax'`, and 24 h to
  match the token. The old endpoint set a 7-day cookie around a 24-hour token, with neither
  attribute.
- **`POST /api/oauth/register-oauth` is removed**, not deprecated. Every `oauth_pending` token
  ever minted is still validly signed and has no expiry, and removing the only endpoint that
  exchanged one is what makes them worthless. Every refusal answers 400 with one message.
- `RegisterView` removes a legacy `?oauth_token=` from the address bar with `router.replace`
  before it makes any request, and uses nothing from it.

⚠ **A legacy pending token is still a valid signature.** `AuthService.derive` accepts any payload
the secret verifies and checks no `type` claim, so a leaked `oauth_pending` token presented as a
bearer passes the S-01 guard as a "user" with no `id`, `orgId` or permissions. Measured over the
whole route table: every org-scoped route answers 403 (the tenant guard) or 422 (S-15), and the
only 200 is `GET /api/auth/me` echoing the token's own claims back. That is benign, and nothing
mints a typed token any more. But a future JWT type signed with this secret would inherit the same
confusion, so give it its own secret, as FR-14.20 did for the desktop.

**Tests:** `oauth-register-url-token.flow.test.ts` covers the vector (red on master, above).
`oauth-pending-registration.flow.test.ts` covers the fix:

- end to end through the real callback: the cookie's attributes, the prefill, the sign-up, the
  session cookie, the sign-up cookie cleared, and a second use refused;
- the stored identity wins over anything in the body, and with no cookie the sign-up is refused
  even when the body carries a valid token;
- the code is stored hashed and the claims are stored, not a token;
- a read does not consume the code;
- single use, including two concurrent submissions;
- a failed sign-up releases the code;
- one refusal message for expired, unknown and non-string codes.

`e2e/tests/oauth.spec.ts` checks that the prefill comes from the server, and that a planted
`?oauth_token=` is stripped and not used.

---

## S-20 — OAuth linked an existing account on an unverified provider email (Critical, **fixed 2026-10-01**)

> Not in the original review. Found while re-reviewing `getOrCreateUser` — the same function S-17
> hardened. S-17 stopped a stranger JOINING an org; this is the EXISTING-member path it left alone,
> and it is a full account takeover of any member, admins included.

**Where:** `services/src/biz/oauth.service.ts#getOrCreateUser`, and the five `userInfoFetcher`s in
the same file.

```ts
let user = await User.findOne({ email: info.email, orgId: org._id })
if (user) { /* link this provider identity onto them, and sign in */ }
```

The member was found by `info.email` alone, and the provider's email was trusted as proof of who
the caller is. But an email is proof of identity only if the PROVIDER verified it, and two of the
five send an address they never verified:

- **Microsoft** — Graph `/me` returns `mail || userPrincipalName`. `mail` is set by the admin of
  **any** Entra tenant and verified by nobody. Production's Microsoft OAuth app is **multi-tenant**:
  the start redirect uses `/common`, and Microsoft serves the login page for both `/organizations`
  and `/consumers`.
- **Facebook** — gives no verification signal at all.

So this is the published **"nOAuth"** pattern, end to end:

```
1. attacker creates their own Entra tenant
2. gives a user there  mail = <victim admin's address>
3. GET /api/oauth/microsoft?org_slug=<victim org>&mode=login
   → the member is found by email
   → the attacker's Microsoft identity is linked onto that member
   → a JWT for the victim comes back
```

The victim can be an org **admin**, so the attacker lands with accounting and payroll access. S-17's
invite requirement does **not** cover this: the victim already IS a member, which is exactly the
branch the attack takes. Google (`verified_email`) and LinkedIn (`email_verified`) do send a signal,
and GitHub is safe on its `/user/emails` path — but the old code ignored all three.

### Fix

An OAuth identity is proof of an email, and only of a VERIFIED one. `getOrCreateUser` now resolves
the caller in this order:

1. **Linked identity first.** `oauthProviders: { $elemMatch: { provider, providerId } }` within the
   org. A linked identity signs in whatever its email now says — that link was written on an earlier,
   already-authorised sign-in, so honouring it again grants nothing new.
2. **Email match links ONLY on a verified email.** `OAuthUserInfo` gains `emailVerified: boolean`,
   set by each fetcher from the provider's own signal — Google `verified_email === true`, LinkedIn
   `email_verified === true`, GitHub by confirming the chosen address against `/user/emails` (the
   public `data.email` path is now checked against that list too, not trusted blind), and **always
   `false` for Microsoft and Facebook**. An unverified email that matches a member is **refused**,
   and links nothing.
3. **Invites.** A `targetEmail` pin only means something with a verified email — an unverified
   address is forgeable, so a pinned invite plus an unverified email is refused. Unpinned invite
   codes are unchanged: they are bearer secrets.

**Deactivated users.** Password login refuses `!user.isActive` (`auth.service.ts:191`); the OAuth
path never checked it, so a disabled user could still sign in with Google or any already-linked
identity. `getOrCreateUser` now refuses `isActive === false` on **both** the linked-identity lookup
and the email match. `redeemLoginHandoff` (the S-05 handoff) re-checks `isActive` as well, closing
the window where an admin disables an account between the callback minting the handoff and the SPA
redeeming it.

**One refusal, so it is not a membership oracle.** The three refusals that turn on *who the caller
is* — not a member, a member whose email was not verified, a deactivated member — are the **same
string**, which keeps the existing phrase *"Ask an administrator for an invitation"*. The specific
reason goes to a server-side log line, without the email. (The invite-specific refusals — wrong org,
wrong pinned email, pinned-but-unverified — keep their own messages: the caller already holds the
invite code, so those leak nothing about membership.)

**User-visible change.** An existing password user who signs in for the FIRST time with **Microsoft**
or **Facebook** (or any provider that did not verify the address) is no longer linked automatically;
they get *"This sign-in can't be used for …. If you already have an account there, sign in with your
password, or with the provider you linked before. Ask an administrator for an invitation."* They sign
in with their password (or a verified provider) and the link is made then. Google/LinkedIn/GitHub
users with a verified address are unaffected.

**Not changed, deliberately:** `registerWithOAuth` still creates a **new** org's admin from an
unverified email. That path creates a brand-new identity rather than taking over an existing account,
and the address is scoped to the new org (the `{email, orgId}` index is per-org), so there is no
victim to impersonate. Tightening it (e.g. requiring a verified email, or email activation of the new
admin) is a separate hardening, not part of this takeover fix.

**Tests:** `oauth-hardening.flow.test.ts` — the S-20 block. Negatives: a Microsoft, a Google
(`emailVerified:false`) and a Facebook identity whose email equals an existing member are each refused
and link nothing; a pinned invite plus an unverified email is refused; a deactivated member is refused
both by a linked identity and by a verified email match; and not-a-member / unverified / deactivated
all return the identical string (no oracle), which does not contain the address tried. Positive
controls: an already-linked identity signs in on an unverified email; a verified Google email links; an
unpinned invite still works; and the S-05 handoff refuses to redeem for a member deactivated after the
callback. The existing `oauth.flow.test.ts` link/invite tests gained `emailVerified: true` and an
active member, since the fix (correctly) refuses an unverified email and an inactive account.

⚠ **Ops:** anyone who linked a Microsoft or Facebook identity to an existing account before this
landed did so on an unverified email. Worth auditing: `users` with a `microsoft` or `facebook` entry
in `oauthProviders`, cross-checked against who should control that address.

### Addendum — re-review, 2026-10-10

This section was written with the fix. A re-review against the code as it now stands found that two
of its statements are out of date, and found one gap the fix left latent.

1. **"Unpinned invite codes are unchanged: they are bearer secrets" left an account pre-hijack open.**
   - **The gap:** a holder of an unpinned invite could found an account on an address they never proved (any Entra tenant's `mail`).
   - **The consequence:** that address is the person's sign-in and password-reset address everywhere. Whoever really owns it would later reset into an account the attacker's provider identity still opened.
   - **Closed 2026-10-05** by PR #100 (`9951cc0`; tests `9699da2`): `resolveOAuthJoin` refuses an unverified email that would found a person. The invite is untouched, so it can still be completed with a password.
   - **Tests:** the positive control above now uses a verified email, and an unverified one is asserted refused with the invite unspent.
2. **"Not changed, deliberately: `registerWithOAuth` …" no longer holds.** Founding an org now requires a provider-verified email. Both `registerWithOAuth` and the callback's register mode refuse `unverified_email`.
3. **Latent: a provider answer with no account id.**
   - **The gap:** `providerId` is what every linked identity is found by: `getOrCreateUser`, `signInWithOAuth` and `resolveOAuthJoin` all `$elemMatch` on it. A userinfo error body has no `id`, and the fetchers passed that through as `undefined`; GitHub's turned it into the string `"undefined"`.
   - **Why nothing matched:** the driver's default sends `undefined` as `null`, which matches no stored link. Measured against this schema, with `ignoreUndefined: true` the key is dropped instead, and the lookup matched an admin with a linked Google identity.
   - **Fixed 2026-10-10** in PR #123 (`1cd1bb3`): `fetchUserInfo` refuses an answer that names no account. The tests fail with the guard removed.

**Production, counts only, 2026-10-10:**
- no Microsoft or Facebook links on any user or identity;
- no inactive OAuth-linked users;
- no OAuth-created users since 2026-10-01, so the pre-hijack window went unused;
- no unconfirmed identity links.

---

## S-21 — An org admin could read, rewrite and deactivate any org's users (Critical, **fixed 2026-10-02**)

> Not in the original review. Found on 2026-10-02 while planning the multi-org sign-in, which makes
> every per-org `User` row a credential worth guarding.

**Where:** `api/src/controllers/user.controller.ts`: `GET`, `PUT` and `DELETE /:userId`, and
`services/src/dao/user.dao.ts#findByIdSafe`.

```ts
const found    = await userDao.findByIdSafe(userId)        // GET    — findById(id)
const existing = await User.findById(userId).exec()        // PUT    — then userDao.update(userId, …)
await userDao.update(userId, { isActive: false, … })       // DELETE — findByIdAndUpdate(id)
```

The `:userId` came from the URL and the org never took part in the lookup. The #41 tenant guard
checks `:orgId` against the token, and here `:orgId` is the caller's **own** org, so
`/org/<mine>/user/<yours>` went straight through to another organisation's user.
`tenant-isolation.flow.test.ts` could not see it: its probe walks routes whose only parameter is
`:orgId`, and its header explains that `/:id` routes need a seeded record in the other org to probe
honestly.

The handlers require `role === 'admin'`, and anyone can be an admin by registering an org. With S-06
still open (it was fixed later the same day), the activation token came back in the register
response, so this attack needed no email access:

```
1. POST /api/auth/register              → my org; activate with the token in the response
2. PUT  /api/org/<my org>/user/<victim> {password, role, email}
3. POST /api/auth/login {orgSlug: <victim org>, username: <victim>, password}
```

A user id is not a secret. Ids appear in API responses, audit-log `entityId`s and every JWT's `id`,
and ObjectIds are partly sequential. The same routes also handed over the victim's profile (`GET`)
and could lock them out (`DELETE`). `PUT` echoed the updated document back **with its argon2 hash**,
and `POST` echoed the new user's hash.

### Fix

- `userDao.findInOrg(id, orgId)` and `userDao.updateInOrg(id, orgId, data)` take the org from the
  URL. That is the caller's own org, because the tenant guard has already run. A foreign id is
  simply not found, and gets a 404.
- `findByIdSafe` is gone, so the unscoped form cannot be picked up again by accident.
- A malformed id is now a 404. It used to be a 500 from a Mongoose `CastError`.
- No `/user` response carries `password` any more, matching the list endpoint (FR-11.3).

**Tests:** `user-admin-idor.flow.test.ts` covers:
- a cross-org `GET`, `PUT` and `DELETE`, each a 404 that leaves the target unchanged (password, role,
  email, `isActive`);
- a malformed id;
- a control: the same admin still reads, edits and deactivates users of their own org, and the `PUT`
  response no longer carries the hash.

⚠ **The wider pattern is not closed by this.** About 90 lookups in 35 controllers take a record by
`_id` alone. Many probably re-check `orgId` after loading; that is unmeasured. Extending the
tenant-isolation probe to `/:id` routes with a seeded foreign record would measure it.

⚠ **Ops:** check whether this was ever used. Look for audit-log entries with `module: 'admin'`,
`entityType: 'user'` and `action: 'update'` or `'deactivate'` whose `entityId` is a user in a
**different** org from the entry's own `orgId`. Any such row is a cross-org write.

---

## S-22 — A stale cookie overrode the bearer token; any validly signed JWT was a session (Low, **fixed 2026-10-04**)

> Not in the original review. Found while planning the multi-org sign-in, which will keep a
> separate session in each browser tab.

**Where:** the token derivation in `api/src/auth/auth.service.ts` and the seven
`*-api/src/auth/app-auth.service.ts` copies, and the session cookie in five controller blocks.

```ts
const token = cookie?.auth?.value || (Bearer header) || ''
const user  = (await jwt.verify(token)) ? (payload as UserTokenized) : null
```

1. **The cookie won.** Every SPA sends a bearer token from its own storage. No UI ever calls
   `POST /auth/logout`, so the httpOnly cookie of an earlier sign-in survives, and it silently
   replaced the token the caller had chosen: the request ran as whoever the cookie named. Today that
   is a wrong-account bug. With one session per tab (two tokens, one shared cookie) it would act in
   the wrong organisation.
2. **A verified signature was taken as a session.** Nothing checked the payload's shape. Until S-19
   the `oauth_pending` JWT, signed with the same secret and carrying neither `id` nor `orgId`, passed
   every guard as a signed-in user.
3. **The OAuth callback's cookie outlived its token**: `maxAge: 7 days` on a 24-hour token. That is
   how five hand-copied cookie blocks drift.

### Fix

- **`services/biz/session-token.ts`**, used by all eight plugins (the seven copies remain
  byte-identical):
  - `pickSessionToken`: a non-empty `Authorization` header is used exclusively, and the cookie only
    when no header is sent. An invalid bearer token is a 401, never rescued by the cookie. An empty
    `Bearer ` counts as no header, because some scripts send one on login.
  - `asSessionUser`: a verified payload is a session only with a string `id` and `orgId` and no
    `type`.
- **`api/src/auth/session-cookie.ts#sessionCookie()`** replaces the five blocks, so the
  cookie lives exactly as long as the token.

Nothing in the SPAs relies on the cookie, because every API call carries the bearer header. The
cookie still serves the requests that send none: the download links that are top-level navigations,
and the desktop redeem.

**Tests:** `auth-precedence.flow.test.ts`:
- a bearer beats the cookie;
- the cookie alone still works;
- an invalid bearer is a 401 despite a valid cookie;
- an empty `Bearer ` falls back to the cookie;
- three non-session payloads are refused (the old `oauth_pending` shape, an `id` with no `orgId`, a
  typed token);
- the OAuth callback's cookie carries `Max-Age=86400`.

---

## S-23 — An OAuth sign-in ignored permission sets (Medium, **fixed 2026-10-04**)

> Not in the original review. Found while planning the multi-org sign-in, where every org switch
> must mint the same claims a password sign-in does.

**Where:** `services/src/biz/oauth.service.ts`: the end of `getOrCreateUser`, and
`registerWithOAuth`.

```ts
const tokenized: UserTokenized = {
  id, email, username, firstName, lastName, role, orgId,
  permissions: [...user.permissions],   // the ROLE's defaults
  ownRecordsModules: [],                // always empty
}
```

Password login builds a session through `tokenize()`, which honours the user's permission sets. The
OAuth path built a second answer by hand:

- **A user narrowed by a permission set got the role's full rights with Google.** Take an
  `accountant` placed in a read-only set: read-only with a password, full accountant rights through
  the provider.
- **Own-records limits were dropped.** `ownRecordsModules` was always empty, so a salesperson
  limited to their own sales saw everyone's.
- **The Administrator set's every-permission never applied**, so an admin signing in with Google
  lacked `admin.audit` and the rest.
- **No `operatorCode`**, the fiscal operator a POS receipt is printed under (Н-18).

The two OAuth paths that create users also skipped what `register()` does:
- An **invited** user got no operator code and no role history.
- An **OAuth sign-up's org** got `modules: []`, no permission sets and no app rows, and its founder
  no operator code or role history. The founder therefore held the admin role's defaults rather
  than the Administrator set's every-permission.

### Fix

- **`getOrCreateUser` returns `tokenize(user)`.** One answer to "what may this person do", whichever
  way they signed in.
- **An invited OAuth user gets an operator code** (`allocateOperatorCode`) **and a role-history
  entry**. Their permissions stay the invite's role, as S-17 decided.
- **`registerWithOAuth` builds the org `register()` builds.** The settings come from the new
  `defaultOrgSettings()`, and ownership, app rows, permission sets and the Administrator set come
  from the new `provisionNewOrg()`. Both are now shared with `register()` instead of copied. The
  founder also gets an operator code and role history, and the session comes from `tokenize()`.

**Tests:** `oauth-claims.flow.test.ts`:
- a restrictive set and its own-records limit are honoured through Google;
- the Administrator set expands to every permission;
- an invited OAuth user gets an operator code and role history, and the session carries the code;
- an OAuth sign-up gets modules, app rows, permission sets, the Administrator set and an operator
  code.

Red before the fix: 0/4.

⚠ **Not changed:** an invite accepted through `register()` (password) still puts the new user in the
org's default "Member (Read Only)" set whatever role the invite names, so an invited accountant is
read-only until an admin changes the set. That is the opposite drift, and belongs to the
membership work.

---

## S-24 — Production ran without `NODE_ENV=production` (High, **fixed 2026-10-05**, config; image 2026-11-23)

> Not in the original review. Found on 2026-10-04 by the S-07 field test: production still answered
> a CORS preflight from `http://localhost:4021`, an origin the allow-list admits only outside
> production.

**Where:** the deployment, not the code. `lgr-config` (lgr-deploy `k8s/base/configmap-lgr-config.yaml`),
the Deployment and the Dockerfile never set `NODE_ENV`, so every `NODE_ENV === 'production'` check
in the app was false in production:

- **The S-02 boot guards never ran.** `requiredSecret()` refuses to start in production with a
  missing, default or short `JWT_SECRET` or `DESKTOP_TOKEN_SECRET`.
  - `JWT_SECRET` happened to be a real 64-character value, so user sessions were not forgeable.
  - **`DESKTOP_TOKEN_SECRET` was not set at all**, and silently fell back to the committed
    development default. Production signed desktop access tokens (FR-14.20) with a published key,
    which is exactly the case its own docstring warns about: *"a published key that mints tokens
    for any desktop of any org."*
  - **No desktop was enrolled yet** (0 rows in `desktops`), and a desktop token is honoured only
    after its desktop row is re-read, so nothing could be impersonated. The first enrolment would
    have made it exploitable: the native fiscal bridge and `/api/desktop/v1/*` accept these tokens.
- **The session cookies went out without `Secure`.** That covers `auth`, `oauth_state` and
  `oauth_handoff` on lgrai.app.
- **CORS answered the Vite dev ports** (S-07's allow-list keys its dev-only origins off `NODE_ENV`).

### Fix (configuration, lgr-deploy)

1. **`6ace09e`** sealed a fresh 48-byte random `DESKTOP_TOKEN_SECRET` into `lgr-secret`
   (`kubeseal --raw`, piped straight from `openssl` so the plaintext was never stored), and confirmed
   the cluster Secret held it (length only) before going on.
2. **`078ca28`** set `NODE_ENV: production` in `lgr-config`, and the pod was restarted.
   - Every `requiredSecret()` was checked first (lengths and not-the-default only).
   - The new pod came up 1/1 with no restarts, so the guards passed.

**Verified on lgrai.app:**
- the running config's desktop key is no longer the default;
- `Set-Cookie: auth=…; Max-Age=86400; Path=/; HttpOnly; Secure; SameSite=Lax`;
- the S-07/S-08/S-22 field test passes 9/9.

### The image defaults to production (2026-11-23, #920)

Found again by S-11's fix (#916): a global started from the image without `lgr-config` would still
have run as development, so every guard above depended on a config map being present. The root
`Dockerfile`'s runtime stage now sets `ENV NODE_ENV=production`; `lgr-config` and the supervisor merely
agree with it.

- **Only the runtime stage.** `deps` and `web` set nothing: under `NODE_ENV=production`, `bun install`
  leaves out the devDependencies the SPA is built with. `unit/image-layers.test.ts` holds both facts.
- **What it changes, by consumer:**
  - *lgrai.app* (`scripts/deploy-prod.sh`): nothing. `lgr-config` already sets `NODE_ENV: production`.
  - *Masters*: nothing. They run the `lgr-server` image (`packages/server/packaging/docker/Dockerfile`,
    built from the .deb), not this one, and the supervisor sets `NODE_ENV=production` for the API
    after the operator's `api.env` in every install (`packages/server/src/config.rs`).
  - *The root `docker-compose.yml`*: its `app` service is the local development stack (a published
    `JWT_SECRET` default, no desktop or node token secret), which production would refuse. It now sets
    `NODE_ENV: "development"` explicitly, with a comment saying how to run it as production instead.
  - *CI*: no job builds or runs this image (`server-release.yml` builds the `lgr-server` image).
- ⚠ **`lgr-qa`**, if it still runs this image, is not managed from lgr-deploy: its next image refuses
  to start there unless it sets strong `JWT_SECRET`, `DESKTOP_TOKEN_SECRET` and `NODE_TOKEN_SECRET`, or
  `NODE_ENV` itself.

---

## S-25 — By-id routes in 21 controllers ignored the org (Critical, **fixed 2026-10-23**)

> Not in the original review. Found on 2026-10-20 while writing FR-20, which needs every by-id
> route scoped before any mirror exists (FR-20.7). Same class as S-21, in 21 more controllers.
> Reported and fixed privately ([GHSA-mfh7-36vq-fhhp](https://github.com/gjovanov/lgr/security/advisories/GHSA-mfh7-36vq-fhhp)).

**Where:** 21 controllers across `accounting-api`, `invoicing-api`, `payroll-api`, `portal-api` and
`warehouse-api`, through the DAL base repository (`dal-mongo/src/base.repository.ts`), whose
`findById`, `update` and `delete` take an id and nothing else:

```ts
const item = await r.bankAccounts.findById(params.id)            // GET    — any org's
const item = await r.bankAccounts.update(params.id, body as any)  // PUT    — findByIdAndUpdate(id, body)
await r.bankAccounts.delete(params.id)                            // DELETE — any org's
```

The #41 tenant guard checks only that the URL's `:orgId` is the caller's own. The `:id` after it can
name a document of any org, and `tenantPlugin` filters nothing. So `/org/<mine>/…/<yours>` reached
another organisation's bank accounts, tax returns, fixed assets, cash and payment orders, payslips,
timesheets, price lists and inventory counts, and the journal entries, movements and payments of any
invoice (`GET /invoicing/stats/invoice/:id`).

- **Read, change, delete:** through GET, PUT and DELETE by bare id.
- **Move:** most of the PUTs passed an unvalidated body to `findByIdAndUpdate`, so a body carrying
  `orgId` re-parented the document. The first version of the fix still allowed it with an update
  operator, `{"$set": {"orgId": …}}`: review caught it before the merge.
- **Who:** any signed-in user, and registration is self-service. Ids are ObjectIds, which are partly
  sequential within one API process.

### Fix

- `findByIdInOrg`, `updateInOrg` and `deleteInOrg` on the DAL filter by `{_id, orgId}` in one
  operation. `updateInOrg` drops `orgId` and `_id` from the data, refuses any top-level `$` key
  (422), and updates with an explicit `$set`. Every by-id route uses them with the URL's `:orgId`.
- A PUT without a full body schema refuses `orgId` outright (422).
- Two tests guard the property:
  - `tenant-isolation.flow.test.ts` walks the real route table, calls every by-id route with another
    org's document and with an update operator, and fails if anything leaks or moves;
  - a static check fails on any controller that passes a URL id to an unscoped repository method. It
    caught 7 such calls added by later work before the merge.

### Was it used?

A read-only check of production's audit log on 2026-10-23 found no sign of it. There are only 25
audit entries of the affected types, 7 of them updates or deletes, and none names a document of
another org or changes an `orgId`. Reads were never audited, so a cross-org read cannot be ruled
out this way.

---

## S-26 — PDF rendering served the working directory on every interface (Medium, **fixed 2026-10-23**)

> Found on 2026-10-20 while writing FR-20 (FR-20.25). Reported and fixed privately
> ([GHSA-76q2-87cq-2rvm](https://github.com/gjovanov/lgr/security/advisories/GHSA-76q2-87cq-2rvm)).

**Where:** `reporting/src/pdf/base.pdf.ts` rendered through `md-to-pdf` 5.2.5 with `{ content }`
input and no `basedir`. md-to-pdf then served `process.cwd()` with `serve-handler`, through
`http.createServer(…).listen(port)` with no host: on every interface, with directory listings, for
the whole of each render. Chrome itself was driven over a DevTools port.

Anything that could reach the pod's IP while a document printed could fetch any file under the
app's working directory: other pods on the cluster network, and the nodes. On a developer machine,
and later on an on-prem master or a desktop, the same listener faced the LAN. The production image
held no secrets there (checked 2026-10-23 alongside S-10).

### Fix

- The markdown becomes HTML in-process (`marked`). Chrome gets it with `page.setContent` and prints
  it with `page.pdf`, so nothing is served.
- Chrome keeps its sandbox unless the process is root.
- `PDF_RENDERER=md-to-pdf` restores the previous renderer for one release.
- A unit test watches the OS socket table during a render, and fails on any listener in the
  process or on a non-loopback address.

Chrome itself is driven over its DevTools WebSocket, which it binds to 127.0.0.1 during a render:
reachable from the same machine (in production, the same pod) only. The first version drove it over
a pipe, which opens no port, but Bun 1.3.10 loses CDP messages on that pipe (10 of 60 renders
stalled in the production image, against 0 of 100 over the WebSocket), so the WebSocket became the
default the same day (`PDF_CHROME_PIPE=1` restores the pipe). On production after that change, the
pod listened on the API's 4001 and on one loopback port per render, nothing else. FR-20's masters
need the loopback port closed before P1 ships.


---

## S-27 — Import uploads wrote outside the upload directory (Critical, **fixed 2026-10-23**)

> Found on 2026-10-23 while making stored file paths relative (FR-20 P0b-8). Same class as S-03,
> in the two writers S-03 did not reach. Reported and fixed privately ([GHSA-f2fv-8rm4-9c9x](https://github.com/gjovanov/lgr/security/advisories/GHSA-f2fv-8rm4-9c9x)).

**Where:** `POST /api/org/:orgId/bills/import/extract` and `POST /api/org/:orgId/doc-import/extract`
built the stored name with `` `${Date.now()}-${f.name}`.replace(/[^\w.\-\/\\]/g, '_') ``. The filter
kept `/` and `\`, so a multipart part named `x/../../../../<anywhere>` was written wherever `join`
resolved it.

- **Who:** any signed-in user. Neither endpoint checks a permission, so this included `member` and
  `nra_auditor`. Registration is self-service.
- **What:** any file the process can write. The container runs as root with a writable root
  filesystem, and Bun runs the TypeScript sources, so this reached code execution. It also reached
  every other org's uploaded documents.

### Fix

- Both endpoints write through `stampedUploadPath()`, which keeps only the last component of the
  name, for POSIX and Windows separators alike, and checks the result with `containedJoin()`.
- `file.service#uploadFile` (no callers) gets the same treatment.
- `upload-filename.flow.test.ts` posts hostile names over HTTP with a hand-written multipart body.
  It fails on the previous code.

### Was it used?

Read-only checks on production on 2026-10-23 found no sign of it:
- every `File` row's path lies in its own org's directory, and no stored name carries a path;
- nothing on the upload volume is outside its layout;
- nothing in the container was written since that day's restart except caches.

A user could have deleted their own `File` row, and the container filesystem from before that
restart is gone, so this cannot rule out use whose trace was removed. After the deploy, a probe
with a traversing name stayed inside the org's directory on both endpoints.

The container ran as root (S-10's open half, closed the same day). That is what let a file write
reach the whole container, application code included. It now runs as uid 1000 on a read-only root
filesystem, so the same bug could write nowhere but the uploads volume, `/tmp` and the app's home.


---

## S-28 — Role permissions not enforced on writes (High, **fixed 2026-10-23**)

> Found on 2026-10-23 while fixing S-27, whose upload routes checked no permission. Reported and
> fixed privately ([GHSA-gg6h-4gv9-w2hx](https://github.com/gjovanov/lgr/security/advisories/GHSA-gg6h-4gv9-w2hx)).

**Where:** every write in the accounting, invoicing, payroll and warehouse APIs, about 140 routes.
They checked the session, the org in the URL (#41) and the home, and nothing else.
`AppAuthService` defined an `access({ permission })` macro, and no controller there used it.

- **Who:** any member of the org, including `member` and `nra_auditor`, read-only by design. The
  NRA auditor account exists for a tax inspector.
- **Exposure on the day:** none. Every active user in the customer orgs was an `admin`.

### Fix

- `services/biz/route-permission.ts` resolves every write under an org to a rule: `need`, `self`
  or `member`. It is enforced in a transform hook in all eight auth plugins, before validation, so
  a refusal is a 403, never a schema. A write with no rule is refused.
- `spaErrorHandler` passes a thrown status through. It used to turn the refusal into a 500.
- `POST /audit-logs` takes notes only. Any member could write any action into the trail.
- `route-permission.flow.test.ts` walks the route table, and fails without the guard.

## S-29 — Role permissions not enforced on reads (High, **fixed 2026-10-25**)

> Found on 2026-10-25 while designing FR-20's till PINs (plan step P1-5), which put more `sales`
> sessions at tills. Reported and fixed privately ([GHSA-9h98-9jvm-p9qw](https://github.com/gjovanov/lgr/security/advisories/GHSA-9h98-9jvm-p9qw)).

**Where:** every `GET` under `/api/org/:orgId`, except a few admin surfaces that check a role
themselves (backups, desktops, the Files app, invites, integrations, permission sets, the SUPTO
export).

**How it was measured:** a probe of all 156 such routes on master `693c06c`, as each of the seven
non-admin default roles.

**What it found:** every route of payroll, accounting, the audit log, invoicing, POS and inventory
answered as it does to an admin. S-28 had closed the same gap for writes.

| Data | Who should read it | Who could read it anyway |
|---|---|---|
| Payroll: employees, payslips, runs, timesheets | `payroll.*` | `accountant`, `warehouse_manager`, `sales`, `nra_auditor` |
| Accounting: ledgers, bank accounts, statements, tax returns | `accounting.*` | `hr_manager`, `warehouse_manager`, `sales` |
| The audit trail | `admin.audit` | every member |
| Invoices, contacts, orders | `invoicing.*` | `hr_manager`, `warehouse_manager` |
| POS sessions and transactions | `pos.*` | `accountant`, `hr_manager`, `warehouse_manager`, `member` |

- **Who:** any member of the org, including a cashier (`sales`) and the tax inspector's account
  (`nra_auditor`), which could read every employee's salary.
- **Exposure on the day:** none. Every active user of the customer orgs was an `admin`.

### Fix

- `services/biz/route-permission.ts`: `PREFIX_READ_RULES`, plus exact rules, in S-28's three kinds.
  - A module's reads accept any permission of that module.
  - Reference data that another app reads also accepts that app's module. The rules come from a
    scan of every `*-ui` package for the routes it calls.
  - A GET with no rule is refused. The eight auth plugins run `permissionRefusal` in the same
    transform hook as the write rules.
- **The audit trail** is `admin.audit`'s. Anyone else reads the history of one record, in a module
  they read (`auditReadScope`).
  - Found on the way: the record panels sent `entityId`, which the list dropped, so each panel
    showed every record of its type.
- `GET /digest/last-run` is admin-only, like its siblings (#31).
- An org is serialised without its integration fields' tokens. Nothing wrote them, but two routes
  returned `settings` whole to every member.
- `read-permission.flow.test.ts` walks the route table and holds each default role to every read of
  every app it may open.

## S-30 — A fiscal device's TCP target reached internal addresses (High, **fixed 2026-10-26**)

> Found on 2026-10-25 during FR-22's review of the till and fiscal-device screens. Reported in a
> private draft advisory and fixed in #257, whose wording does not describe the flaw. The advisory was
> published on 2026-10-26, once the fix had been verified on production
> ([GHSA-5qqr-5jf7-pq2q](https://github.com/gjovanov/lgr/security/advisories/GHSA-5qqr-5jf7-pq2q)).

**Where:** `POST` / `PUT /org/:orgId/fiscal/device` and `/fiscal/device/:id/connect`
(`api/src/controllers/fiscal-device.controller.ts`), and `connectDevice` /
`buildConnectionConfig` in `fiscal/src/fiscal-device.service.ts`.

**What was wrong:** an earlier hardening (labelled H6 in the code) checked a TCP device's address on
create, but only when one was given, and only by string prefix (`127.`, `169.254.`, `::1`,
`localhost`).
- A device saved with no address connected to `127.0.0.1`: `buildConnectionConfig` fell back to it.
- `127.1`, `0.0.0.0`, `::ffff:127.0.0.1`, the private ranges and any hostname resolving to them
  passed the check.
- `PUT` checked nothing.
- `/connect` opened a socket to whatever was stored, on a port the user chose.

- **Who:** an `admin`, `manager` or `warehouse_manager` of ANY org, which on lgrai.app means anyone
  who signs up.
- **Impact:** the server opened connections to internal host:port pairs and sent fiscal-protocol frames
  there. That maps the cluster network and the pod's loopback services from success and timing. The
  fiscal framing limits the payload, but the boundary between a tenant and the cluster was crossed.
- **Exposure on the day:** none found. Production held no TCP fiscal device at all, only two
  `browser` ones.

### Fix

- `fiscal/src/tcp-target.ts` holds one check, `resolveFiscalTcpTarget(host, policy)`. It runs at the
  point the socket opens (`connectDevice`), so rows stored before the fix are covered too.
  - A TCP device must name a host. `buildConnectionConfig` no longer falls back to `127.0.0.1`.
  - The host is resolved once, and the socket connects to that address, never re-resolving the name.
  - Loopback, unspecified, link-local, multicast and reserved addresses are refused, in their
    IPv4-mapped and NAT64 forms too (`classifyAddress`).
  - `fiscalTcpPolicy(nodeRole())`: on lgrai.app (`global`) the private and CGNAT ranges are refused as
    well. An on-prem master (FR-20) reaches its own LAN.
- Create and update refuse early with 400 (`missing_host`, `unresolvable`, `forbidden`). `/connect`
  answers 422 and does not mark the device `error`.
- The POS device form asks for an IP and a port for TCP, and offers `browser` first.
- Tests: `unit/fiscal-tcp-target.test.ts`, `integration/fiscal-device-target.flow.test.ts`.
- Verified on production on 2026-10-26: a device with no host, `127.1`, `10.0.0.5` or
  `169.254.169.254` is refused with 400, and nothing is stored.

## S-31 — A document-import conversion confirmed another org's stock movement (Medium, **fixed 2026-11-01**)

> Found on 2026-11-01 while fixing #168. Fixed in #422, whose wording does not describe the flaw, and
> written up here once the fix had been verified on production.

**Where:** `POST /org/:orgId/doc-import/convert` with `target: 'movement'`
(`api/src/invoicing/controllers/doc-import.controller.ts`).

**What was wrong:** the route took movement ids from the body and passed each to `confirmMovement`,
which reads by id alone. The tenant guard checks the org in the path against the caller's, and the
path here was the caller's own, so nothing compared the movement's org with either. S-25 closed this
for the by-id routes of 21 controllers. This route takes its ids from the body, which is why that
sweep did not see it.

- **Who:** a user holding `inventory.write` in any org, which on lgrai.app means anyone who signs up.
- **Impact:** with the id of another org's DRAFT movement, they could book it there: that org's stock
  moved, its valuation entry posted, and the answer named the movement's number and status. Nothing
  else about the movement came back. Only a draft could be confirmed.
- **Why Medium:** it needed an id no route gives to another org, and a draft is short-lived.
- **Exposure on the day:** none found, and not fully provable. This route wrote no audit row, so the
  trail cannot show every use. It does show that none of its rows on a movement names one of another
  org, and production held a single draft movement on the day.

### Fix

- The route reads the draft with `{ id, orgId }` first, so another org's reads as not found, and it
  applies the same warehouse rule as `/warehouse/movement/:id/confirm` (`config/movement-warehouses`).
- `confirmMovement` itself still reads by id, because its callers include the imports. Every door that
  takes an id from a request has to read it in the org first, as this one now does.
- Tests: `integration/movement-warehouses.flow.test.ts`.
- Verified on production on 2026-11-01, with a draft in one demo org and the admin of another: the
  route under the second org's own path answers `ok: false`, `not found`, the route under the first
  org's path answers 403, the draft stays a draft and the stock does not move. The first org's admin
  then confirmed it at the same route, and the stock moved.

## S-32 — A holder of `admin.settings` could change what a permission set grants (Medium, **fixed 2026-11-05**)

> Found on 2026-11-05 while writing FR-27 (#529). Fixed in #530, whose wording does not describe the flaw, and
> written up here once the fix had been verified on production.

**Where:** `POST /org/:orgId/permission-sets`, `PUT /:id`, `DELETE /:id` and `POST /migrate`
(`api/src/controllers/permission-set.controller.ts`).

**What was wrong:** the four routes were open to the admin role or to `admin.settings`, and nothing held the
editor to what they grant. Whatever a set grants, everyone who holds it gets, the editor among them.
Assigning a set to a person (`PUT /user/:id`) was already the admin role's alone, so a holder of
`admin.settings` could not give a set to anyone, but could change what the sets they held, and every other
set, granted.

- **Who:** a member of an org who holds `admin.settings` without the admin role. By default only the admin
  role holds it. It reaches anyone else only if an admin puts it in a custom set or in a user's own
  permission list.
- **Impact:** at their next sign-in, every permission (`isAdmin` on a set they hold): payroll's personal
  data, journal import, approvals. Not the routes that check the admin role by name (users, invites, the
  organization, billing), and nothing outside their own org.
- **Why Medium:** it needs a high privilege that an admin delegated on purpose, and stays inside one org.
- **Exposure on the day:** none. A read-only pass over all 86 organizations on 2026-11-05 found no
  non-admin user holding `admin.settings`, no non-admin user on an `isAdmin` set, no set other than
  "Administrator" with `isAdmin` or an `admin.*` permission (the NRA auditor's `admin.audit` apart), and
  3 audit entries on permission sets in all, every one by an admin.

### Fix

- The four routes answer 403 `Admin only` to anyone but the admin role. Reading the sets stays under
  `admin.settings`. The Permission sets entry in the settings menu is an admin's alone, as invites and
  billing are.
- Tests: `integration/permission-set-writes.flow.test.ts` (12; 7 fail against the previous controller).
  It reads the row after every refused write, and checks that the next session a holder signs in with is
  what it was.
- Deployed as `v20261105-ef6267c150d4`. Verified on production on 2026-11-05 in the demo org, with a
  throwaway holder of `admin.settings` (role `member`): the sets and a person's effective access read 200.
  Editing the holder's own set, editing another set, creating an `isAdmin` set, deleting a set, migrating
  and assigning a set through `PUT user` all answer 403. Every set reads back unchanged, and the holder's
  next session carries what it did. An admin's edit answers 200. The first write probe was a harmless
  description, so a deploy that had not taken effect could not have changed a grant. The throwaway user,
  person and sets were dropped, and none is left.
- FR-27 (#529) gives delegation a bound: `access.roles` can be handed on, and a delegate grants only
  what they hold.

## S-33 — Booking, undoing or reconciling a document in the Files app asked for no write permission (Medium, **fixed 2026-11-06**)

> Found on 2026-11-05 while handling S-32. Fixed in #536, which presents it as bringing Files up to the bar
> the import dialog already had, and written up here once the fix had been verified on production.

**Where:** `POST /org/:orgId/files/commit-batch`, `/:id/commit`, `/delete-batch` and `/:id/reconcile`
(`api/src/files/controllers/file.controller.ts`).

**What was wrong:** the Files app is gated on the admin role or `admin.settings`, and these four routes asked
for nothing else. What a document goes on to do is not the document store's business: committing one issues
invoices and moves stock, undoing one voids the invoices and reverses the movements, and reconciling one
rewrites a booked movement. The import dialog already asked for the write permission of the same target
(`invoicing.write`, `inventory.write`, and the purchases area for a bill). Through Files the same documents
could be booked without it.

- **Who:** a member of an org who holds `admin.settings` without the admin role, and without the write
  permission of what a document books. By default only the admin role holds `admin.settings`. It reaches
  anyone else only if an admin puts it in a custom set or in a user's own permission list, and since S-32
  only an admin can write a set.
- **Impact:** with a document the engine had analyzed, they could issue its invoices or move its stock,
  roll a booked document back (voiding invoices, reversing movements) or rewrite a booked movement. Nothing
  outside their own org, and no permission they could give themselves.
- **Why Medium:** it needs a high privilege that an admin delegated on purpose, and stays inside one org.
- **Exposure on the day:** none. The read-only pass over all 86 organizations made on 2026-11-05 for S-32
  found no non-admin user holding `admin.settings` and none on an `isAdmin` set, so nobody could reach these
  routes without the admin role.

### Fix

- The four routes ask, before the job starts, for what the import dialog asks for the document's target
  (`services/biz/doc-import/target-access.ts`, now shared by both) and answer 403 naming the permission. A
  commit is held to the target the document was analyzed as, an undo to the records it booked (and to
  `inventory.write` when it also removes products), a reconcile to `inventory.write`. `admin` always
  passes.
- Tests: `integration/files-books-access.flow.test.ts` (20; 12 fail against the previous controller). Each
  refusal is followed by a look at what it must not have done: no job started, the document as it was,
  nothing booked.
- Deployed as `v20261106-7b614ec9225f`. Verified on production on 2026-11-06 in the demo org, with three
  throwaway holders of `admin.settings` (role `member`): one with nothing else, one with `inventory.write`,
  one with `invoicing.write`, and three documents of the demo org that cannot book anything. Ten calls a
  holder lacked the permission for answered 403 and named it (`inventory.write` for a receipt, for removing
  products with a rollback and for a reconcile; `invoicing.write` for a cash register day, for a document
  analyzed as a cash sale although its type says movement, and for a batch that includes one), planned or
  executed. The same kinds of call by a holder of the right permission were let through (200 and a job), and
  an administrator's were unaffected. The jobs booked nothing: none of the three documents booked anything,
  and the org's movement and invoice totals were what they were. All 44 checks passed. The first write probe
  was a commit of a document that cannot book anything, so a deploy that had not taken effect could not have
  booked anything. The throwaway users, people, sets, documents and jobs were dropped, and none is left; the
  audit trail keeps its entries for what the test did.
- FR-27 (#529) makes Files a feature of its own with levels.

## S-34 — Analysing a document in the Files app, and a snapshot's diff, asked for no permission beyond the Files gate (Low, **fixed 2026-11-06**)

> Found on 2026-11-06 while closing out S-33, by reading the rest of the Files routes against the same rule.
> Fixed in #541, which presents it as bringing Files up to the bar the import dialog and the stock routes
> already had, and written up here once the fix had been verified on production.

**Where:** `POST /org/:orgId/files/analyze-batch` and `/:id/analyze`; `POST /:id/compare` and
`GET /:id/compare/download`; and the diff that `POST /upload` runs on a snapshot
(`api/src/files/controllers/file.controller.ts`).

**What was wrong:** the Files app is gated on the admin role or `admin.settings`, and these routes asked for
nothing else. Analysing a document writes nothing to the books (since #499 it creates and edits no contact),
but it matches the document against the live catalog, contacts and costs and hands the mapping back, and the
import dialog's analysis asks for the write permission of the same target for that reason (`invoicing.write`,
`inventory.write`, and the purchases area for a bill). A storeAvailability snapshot's diff prints the live
catalog's quantities and prices beside the file's, and reading stock takes an `inventory.*` permission.
Through Files both were open to the gate alone.

- **Who:** a member of an org who holds `admin.settings` without the admin role, and without the permission
  that guards what the route shows. By default only the admin role holds `admin.settings`. It reaches anyone
  else only if an admin puts it in a custom set or in a user's own permission list, and since S-32 only an
  admin can write a set.
- **Impact:** read-only. By uploading a document of their own and analysing it, they could learn which
  products and contacts the org holds, with the costs and prices the mapping carries; by uploading a
  snapshot, the stock and prices it differs from. Nothing was written to the books, nothing reached outside
  their own org, and no permission they could give themselves.
- **Why Low:** it only reads, it needs a high privilege that an admin delegated on purpose, and it stays
  inside one org.
- **Exposure on the day:** none. The read-only pass over all 86 organizations made on 2026-11-05 for S-32
  found no non-admin user holding `admin.settings` and none on an `isAdmin` set, so nobody could reach these
  routes without the admin role.

### Fix

- Both analyze routes ask, before the job starts, for what a commit asks for the document's target (the
  target it was analyzed as, else the one its type implies; `services/biz/files/doc-access.ts`) and answer
  403 naming the permission, all or nothing per batch. The diff, its download and the diff an upload runs ask
  what a read of stock asks, from the same rule table (`permissionRefusal`), so the two cannot drift; an
  upload that may not compare still stores the snapshot and says why it was not compared. `admin` always
  passes.
- Tests: `integration/files-books-access.flow.test.ts` (32; 8 of its 12 new cases fail against the previous
  controller, and the other 4 pin what must not change). Each refusal is followed by a look at what it must
  not have done: no job started, the document as it was, no contact or product made, nothing written for a
  refused diff.
- Deployed as `v20261106-45c0b3a0ab68`. Verified on production on 2026-11-06 in the demo org, with four
  throwaway holders of `admin.settings` (role `member`): one with nothing else, one with
  `inventory.write`, one with `invoicing.write`, one with `inventory.read`, and four documents of the demo
  org that cannot be read or booked. Fourteen calls a holder lacked the permission for answered 403 and
  named it: eight analyses (`inventory.write` for a receipt; `invoicing.write` for a cash register day,
  for a document analyzed as a cash sale although its type says movement, and for a batch that includes
  one, which is refused whole) and six uses of a snapshot's diff, run or downloaded as csv or txt
  (`inventory.read`). The same kinds of call by a holder of the right permission were let through (a job
  for an analysis; for the diff, the 422 a snapshot with no bytes gives, not a 403), and an
  administrator's were unaffected. A holder of nothing else who uploaded a snapshot had it stored but not
  compared, and was told why. Nothing was booked: none of the four documents changed or booked anything,
  and the org's movement, invoice, contact and product totals were what they were. All 64 checks passed.
  The first probe was the analysis of a document with no bytes, so a deploy that had not taken effect
  could only have started a job that fails reading the file. The throwaway users, people, sets, documents
  and jobs were dropped, and the one junk upload the test sends (under an impossible date) was removed
  through the API and from the volume; none is left. The audit trail keeps its entries for what the test
  did.
- FR-27 (#529) makes Files a feature of its own with levels.

## S-35 — A body could name another org's records by id, and the views showed them (Medium, **fixed 2026-11-11**)

> Found on 2026-11-10 while re-checking the Known Issue about the controllers that take any field.
> Fixed in #641, whose wording does not describe the flaw, and written up here once the fix had been
> verified on production.

**Where:** the write routes that take ids in their bodies (about ninety; confirmed on six: cash
orders, payment orders, journal entries, inventory counts, stock movements and invoices, on POST and
PUT), and the views that resolve the ids a document holds: the cash-order, payment-order, invoice,
movement, inventory-count and stock-level lists, a journal entry, a movement, an inventory count, an
invoice, the handover protocol's print, the cash register journal, the sales-history report and the
product ledger.

**What was wrong:** S-25 scoped the id in the URL to the caller's org. The ids INSIDE a body were
stored as sent. A cash order could name another org's contact and accounts, a stock movement another
org's warehouse, product and contact, an invoice another org's contact and products. The views then
looked those ids up by id alone and showed the other org's record: a contact's name and email, an
account's code and name, a product's name and SKU, a warehouse's or bank account's name, and on an
invoice's own page the whole contact (address, tax numbers).

- **Who:** a user holding the write permission of one of those modules in any org, which on
  lgrai.app means anyone who signs up, in the org they create.
- **Impact:** read-only, one record per id. Nothing was written to the other org: posting a journal
  entry already checked its accounts against the entry's org, stock levels are kept per org, and a
  product's cost is updated within its org.
- **Why Medium:** it needed the id of the other org's record, and no route hands one to another org.
  An ObjectId is partly predictable: a record made by the same server process shortly before can be
  guessed from its neighbours, an older one cannot. It read one record at a time.
- **Exposure on the day:** none. A read-only count over all 92 org-scoped models on production,
  made before the fix (346,779 documents, 1,666,748 references), found no reference to a record of
  another org.

### Fix

- `db/plugins/reference-guard.ts`, installed by `tenantPlugin` beside the home guard, so every
  org-scoped model has it and a new one cannot forget it. The reference fields come from the schemas
  (`ref:`), at any depth. A write made inside a request whose NEW references name a record of another
  org is refused with 422 `{ code: 'foreign_reference', path }`: create and save, `insertMany`, the
  update queries (`$set` on dotted, numeric and positional paths, `$setOnInsert`, `$push`,
  `$addToSet`, plain fields) and `bulkWrite`. A saved document is checked only in the paths the save
  changes, and an id already checked in the request is not asked again.
  - An id that names no record passes: old documents keep references to deleted records (tens of
    thousands on production), and a transaction may name what it created a moment ago.
  - Outside a request it is off: scripts, migrations and the test-org copy job write as trusted code.
    Raw driver writes pass, as with the home guard.
- The 17 lookups that resolved stored ids by id alone, in 7 controllers and 3 services, filter by the
  org, so neither side relies on the other.
- Tests: `integration/foreign-references.flow.test.ts` (30: the six routes, each reference field on
  POST and PUT; every kind of write below the routes, refused and allowed; ten views over references
  planted outside a request; a static check on controller lookups) and `unit/reference-guard.test.ts`
  (7). With the guard switched off the 18 write tests fail; with the views reverted the view test and
  the static check fail.
- Deployed as `v20261111-067725690d3b`. Verified on production on 2026-11-11 in the two demo orgs.
  beta-inc held no records, so the check made one throwaway contact and warehouse there. From
  acme-corp, a cash order naming the contact, a receipt into the warehouse and an invoice to the
  contact were each refused with 422 `foreign_reference`, and acme-corp's cash orders, movements and
  invoices kept their counts. The same cash order with acme-corp's own records was stored, its
  list named its contact, and it was deleted. The six lists answered 200. The throwaway rows were
  removed (beta-inc is back to no contacts, warehouses or stock levels); the audit trail keeps its
  entries for what the test did.

## S-36 — A save could set the fields the server sets, on twelve routes (Low, **fixed 2026-11-11**)

> The rest of the Known Issue about the controllers that take any field, listed in `CLAUDE.md` since
> 2026-03-10. S-25 and S-35 had closed its cross-org side. Fixed in #674 and written up here once
> the fix had been verified on production.

**Where:** `POST /` and `PUT /:id` of the twelve controllers that store the request body as the
document: bank accounts, exchange rates, fiscal periods, fiscal years, fixed assets,
reconciliations, cash orders, payment orders, payslips, timesheets, inventory counts and price
lists.

**What was wrong:** `POST /` created `{ ...body, orgId }` and `PUT /:id` set every field the body
named. Nothing told the fields a person fills in from the fields the server sets, so a save could
set the second kind:

- an inventory count's `status: 'completed'`, with an `adjustmentMovementId` of the caller's
  choosing, without the stock adjustment that `POST /:id/complete` books. A completed count is then
  closed to edits and deletes;
- a payment order's `executed`, without its action;
- a cash order's, payment order's or count's number and `createdBy`, on a save (a create already
  set them itself);
- `createdAt` on a create, so a document could be born backdated;
- a payslip's `sealed` and `engine`, which only a payroll run writes;
- who approved a timesheet, who completed a reconciliation, a ledger entry linked to an order or a
  fiscal year.

A dotted key did the same one level down. `updateInOrg` puts the body in a `$set`, so
`{ "lines.0.varianceCost": 999 }` wrote inside a field the handler had just priced.

- **Who:** a member holding the write permission of that module, in their own org.
- **Impact:** the org's own documents, in a module the caller may already write. No other org, no
  other module, nothing read.
- **Why Low:** no permission was crossed. What a save got past was the server's own steps and
  stamps, and the audit log recorded each such save with its real author and the fields it changed.
- **Exposure on the day:** none. A read-only count on production (87 orgs; the twelve collections
  hold 420 documents) found no document whose server-set fields differ from what the server's own
  paths write: no completed count without its stamps or its adjustment movement, no adjustment link
  that names a missing movement or another count's, no executed payment order without its time, no
  number outside the allocator's form, none of the stamps that nothing set, no `createdAt` away from
  the id's own time.

### Fix

- `services/biz/server-owned.ts` lists, per model, the fields only the server sets: a number it
  allocates, who did something, a step that has its own route, a seal, a ledger link. `_id`,
  `orgId` and the timestamps are the server's on every model.
- `clientCreate` and `clientUpdate` hand back the body's own fields. A body may restate a
  server-set field (what a new document starts with, or what the stored one holds), so a document
  sent back as it was loaded still saves. A body that chooses one is refused with 422
  `{ code: 'server_owned_field', path }`. Refused, not dropped: a caller that asked for
  `status: 'completed'` and got 200 would believe it.
- Update syntax in a body (`$set`, a dotted key) is refused.
- A status the screens change with a plain save stays the body's: a fiscal year's lock, a
  timesheet's approval, a fixed asset's disposal. The stamp beside it is set by the server as the
  status changes: a timesheet's `approvedBy`, a reconciliation's `reconciledBy` and `reconciledAt`,
  a price list's `deactivatedAt`. Nothing set these before.
- Tests: `integration/server-owned-fields.flow.test.ts` (195: for each of the twelve routes, what
  its screen sends as the control, then every server-set field on POST and on PUT, another org named
  in a create, and update syntax; the count's and the payment order's actions; the three stamps) and
  `unit/server-owned.test.ts` (52: the rule; every listed field is a path of its schema; a new
  `…By` or `…At` field on these models must be listed or waived; a controller that hands a body to
  the store must be one reviewed for a declared body schema, or go through the guard). With the two
  functions returning the body as it came, 181 of the 195 and 45 of the 52 fail.
- Deployed as `v20261111-890f5d877505`. Verified on production on 2026-11-11 in the demo org. A
  throwaway cash order, payment order and inventory count (no variance, never completed) were made
  with what the screens send. On each, a save that chose a server-set field was refused with 422
  `server_owned_field`, as were `$set` and a dotted key; the payment order was executed by its own
  action, and a stale save could not take it back to a draft; the stock level counted was unchanged.
  The inventory count form, which no browser spec covers, created a count and saved an edit in a
  real browser. The throwaway documents were deleted and the totals are at their baseline; the audit
  trail keeps its entries for what the checks did.
- Left open, inside the caller's own module: a PUT's values are cast, not validated (Mongoose runs
  no validators on an update, so an enum field takes any word), and a POST's schema rejection
  answers 500, not 422 (#675).

## S-37 — A conversion's answer named a price level its reader's role does not see (Low, **fixed 2026-11-12**)

> Found on 2026-11-12 while building on the order conversion. Fixed in #696 and written up here once
> the fix was on production.

**Where:** `POST /org/:orgId/invoicing/internal-orders/:id/convert` and
`POST /org/:orgId/invoicing/orders/:id/convert`.

**What was wrong:** a document's stored price trail (`priceExplanation`) names no price level the
reader's role does not see: a hidden level that won reads "Customer price", a hidden one that lost
is not named (FR-27.11.C.6). The invoice and the till controllers hold that for every answer of
theirs, in one `onAfterHandle`. A conversion makes a draft invoice and answers with it, from the
order controllers, which had no such step. So that one answer carried the trail as stored: the name
of the level the customer resolves to, and the names and figures of the steps that lost to it.

- **Who:** a member whose role does not see every price level, in an org on the roles model, who
  may convert an order.
- **Impact:** for the lines of that one draft, which price level the customer is on and the figures
  of the levels that lost. The line's price itself is the invoice's, which the same person reads
  and issues. Nothing stored was touched, and no screen showed it: the order form reads the
  draft's id and number from the answer and opens the invoice, whose own routes answer by the rule.
- **Why Low:** an insider, in their own org, who may already invoice that customer at that price.
  What was crossed is a level's name and the losing figures, in one API answer.
- **Exposure on the day:** none. A read-only count on production: of 87 orgs one is on the roles
  model, a test copy. Its 3 roles that do not see every level have 3 people, none of them active,
  and of the 5 conversions ever recorded none was made by such a person.

### Fix

- Both routes answer through `lib/reservation-convert#conversionAnswer`, which reads the draft's
  trail by the invoice routes' own rule (`access/price-trails#withVisibleTrails`). What is stored
  is whole, and a role that sees every level is answered exactly as before.
- Tests: `integration/access-price-levels.flow.test.ts`, 2 more: a clerk whose role does not see
  one level converts a customer order, and then a supplier order, of a customer priced at that
  level. The answer names no hidden level, its last step reads "Customer price" with the line's
  price, and the stored trail still names the level. With the two routes answering as before, both
  fail.
- Deployed as `v20261112-2aa489cd1ca2`. On production the deploy was checked: the image, both pods,
  the new code in a pod, the health route. The behaviour is the flow test's. A conversion needs a
  reservation, and one made in the demo org could not be removed again.
- `CLAUDE.md` now says where the rule is held, and that a new route which answers an invoice from
  any other controller says it the same way.

## S-38 — The reports that read a ledger did not answer as the ledger's own page does (Low, **fixed 2026-11-12**)

> Found on 2026-11-12 while adding the stock movements to the contact ledger. Fixed in #704 and
> written up here once the fix was on production.

**Where:** `POST /org/:orgId/reports/{contact-ledger,product-ledger,warehouse-operations}/{run,export}`
and `GET /org/:orgId/warehouse/product-ledger/:productId`.

**What was wrong:** a ledger has a route of its own and a report in the Reports app that reads the
same service. The routes answer by what the caller holds. The reports ran the service with no
caller, and three rules went unheld:

- **The purchases side.** A session without it (FR-26.6: no `purchases` area; `bills.view` on the
  roles model) is shown no incoming document: not in a list, by id, in an export or in the contact
  ledger. The contact-ledger report listed a contact's incoming documents all the same, line by
  line, and counted them in the summary it carries.
- **A movement names no bill** to such a session, on the movement's own routes (#493). The product
  ledger named it, by number and by id, on its route and in its report, and the warehouse-operations
  report listed a delivery under its bill's number.
- **The cost figures.** A role without them (FR-27.11) is sent none. The two ledger reports carry
  the service's whole summary beside their rows, where no column holds it: the contact ledger's
  includes the profitability (the sales less their cost), the product ledger's the current value,
  and the product-ledger report's rows carried each row's running value.

- **Who:** for the reports, a member who holds the Reports app and whose session lacks the purchases
  side or the cost figures. For the product ledger's route, any session without the purchases side
  that reads products or sales documents.
- **Impact:** read-only, in the caller's own org. Through one report, a counterparty's purchase
  documents by line (number, article, quantity, price). The number and the id of the bill behind a
  delivery. Cost-derived totals for one contact or one article. The bill itself still answered 404,
  and nothing stored was touched.
- **Why Low:** an insider, in their own org. The two roles the purchases area was made for (Seller,
  Sales Consultant) do not hold the Reports app, so the document lines were out of their reach; what
  they could read was a bill's number beside a delivery.
- **Exposure on the day:** none. A read-only count on production, each active person read as their
  session is: of 87 orgs one is on the roles model. Of 70 active people 13 are not administrators.
  Five hold no purchases side: none of them could run the contact-ledger or the warehouse-operations
  report, and the four who could read a product's ledger are in two test copies of a shop, where no
  receipt names a live bill. Three hold no cost figures, and none of them could run a ledger report.

### Fix

- A report handler is told what its caller reads beyond the report's own gate
  (`ReportHandlerContext.sees: { bills, costs }`, filled by the reports controller for a run and for
  an export). A handler run with no caller reads everything, as the tests that call one directly do.
- The contact-ledger report reads the service as the route does: outgoing documents only without the
  purchases side, and `withoutLedgerCosts` (the route's rule, moved to the service so both share one
  definition) without the cost figures.
- The product ledger takes `withoutBills`: the row stays, without the incoming document's number and
  id, and a sales document it names stays. It is decided before the rows are sorted, so a sort by
  the invoice column orders nothing by a number that is not shown. Its report passes it, and drops
  the running value and the current value without the cost figures.
- The warehouse-operations report lists a delivery a bill holds under its own number for such a
  caller, as a delivery with no invoice. That is decided where the row's type and number are, so a
  filter by document type reads what the caller is shown.
- Tests: `integration/seller-roles.flow.test.ts` (the product ledger as a Seller; the three reports
  as a session with the Reports app and no purchases area) and
  `integration/access-price-levels.flow.test.ts` (the two ledger reports as a role without the cost
  figures). Each of the five new cases failed before the change.
- Deployed as `v20261112-4299d824ee75`. On production the deploy was checked: the image, both pods,
  the health route. In the demo organization the three reports still answer an administrator with
  their values, and a Seller is still refused the Reports app. The behaviour for a session without
  the purchases side or the cost figures is the flow tests': the demo organization has no delivery
  that a live bill holds, and its Seller holds no Reports app.

## S-39 — A stock movement's total reached a role without the cost figures (Low, **fixed 2026-11-12**)

> Found on 2026-11-12 while adding the Movements list to the contact form (#707). Fixed in #708 and
> written up here once the fix was on production.

**Where:** `GET /org/:orgId/warehouse/movement` and `GET /org/:orgId/warehouse/movement/:id`.

**What was wrong:** a role without the cost figures (`products.costs`) is sent no cost of a movement's
line: a movement read by id carries its lines without them (FR-27.11.C.1). The movement's own total
is those costs summed, and it was sent all the same: `totalAmount` by id, and `total` on every row of
the list, which also took an order by it. A movement of one line gave that line's cost, and with
its quantity the unit cost. The Stock Movement Documents list drew the column for everybody; the
movement's own form already hid its total from such a role.

- **Who:** a member whose role reads stock movements without the cost figures.
- **Impact:** read-only, in the caller's own org: what a delivery, a write-off or a transfer was
  worth at cost, per movement, and which of two cost more. Nothing stored was touched.
- **Why Low:** an insider, in their own org. A role that writes movements always sees the costs
  (`movements.create` implies every price), so only a reader could be in that position.
- **Exposure on the day:** none. A read-only count on production, each active person read as their
  session is: of 87 orgs one is on the roles model. Of 70 active people 13 are not administrators.
  Three hold no cost figures, and none of them may read stock movements.

### Fix

- The list and the by-id answer carry no `total` / `totalAmount` without the cost figures
  (`config/access/fields#redactMovementTotals`). Absent, never blank. A role that sees the costs is
  answered exactly as before.
- Asked to order the list by the total, such a role gets the list in its usual order. An order by a
  figure it is not sent would say which receipt cost more.
- The Stock Movement Documents list (table and cards) and the contact form's Movements list draw the
  Total column only for a role that is sent it.
- Tests: `integration/access-price-levels.flow.test.ts`, 1 more: a reader without the costs gets no
  total by id or in the list, and the list in its usual order when it asks for the total's, by either
  name and in either direction, while the Administrator's answers and order are unchanged. It fails
  on the code before the change.
- Deployed as `v20261112-44c234c411d9`. On production the deploy was checked: the image, both pods,
  the new code in a pod, the health route. In the demo organization the Administrator's list, order
  and by-id answer are unchanged, and both lists draw their Total column. The withheld side is the
  flow test's: it needs a role that reads movements without the cost figures, and the demo
  organization has none.

## S-40 — Converting a proforma made a sales invoice without the right to make one (Low, **fixed 2026-11-12**)

> Found on 2026-11-12 while adding the offer, a second quote that converts (#712). Fixed in #712 and
> written up here once the fix was on production.

**Where:** `POST /org/:orgId/invoices/:id/convert`.

**What was wrong:** converting a proforma makes a draft sales invoice. The route asked only what every
write to a proforma by id asks, a work right on the proforma (FR-27.6: `proforma.create` or
`proforma.edit`), and never whether the caller makes sales documents (`sales-docs.create`). The list
and the form offered the action only to a role that does; the route did not hold the same rule.

- **Who:** a member whose role works proformas and makes no sales documents. Only the roles model can
  hold such a role: on the legacy model `invoicing.write` grants both.
- **Impact:** a draft sales invoice with the proforma's lines, in the caller's own org. Issuing it,
  editing it or deleting it still needed the sales documents' rights, and a role that does not read
  sales documents did not see it in any list.
- **Why Low:** an insider, in their own org, and only a draft came of it.
- **Exposure on the day:** none. A read-only count on production: of 87 orgs one is on the roles model,
  and it has no role that works proformas without making sales documents. One invoice has ever been
  converted from a proforma, by an account allowed to make it.

### Fix

- `/convert` asks for the create right of the kind it makes: `sales-docs.create` for an invoice and,
  since the offer (#712), `proforma.create` for a proforma made from an offer. It refuses with 403
  `capability_required` before anything is written.
- In the same change, and not part of this finding (no right was crossed by them): `/payments` refuses
  a quote, where a payment on a proforma recorded a payment row and its journal entry (production holds
  none); `/convert` refuses a voided quote; and a quote converts once, even for two requests at once.
- The document form's bottom action bar hides an action the role does not hold, as its top bar already
  did (FR-27.7).
- Tests: `integration/access-partitions.flow.test.ts`: a role of the quotes is refused converting a
  proforma into an invoice (403, `sales-docs.create`), with the proforma still a draft and no invoice
  made; it fails with the route's new check taken out. And it converts an offer into a proforma but
  not into an invoice.
- Deployed as `v20261112-8438302454fb`. On production the deploy was checked: the image, both pods,
  the new strings in the bundle, ArgoCD synced. In the demo organization an administrator converts an
  offer into a proforma and into an invoice. The refused side is the flow test's: the demo organization
  is on the legacy model, where no role works proformas without making sales documents.

## S-41 — A member an administrator switched off kept their access (High, **fixed 2026-11-12**)

> Found on 2026-11-12, in the field test of the contact ledger's stock movements: the test's own member,
> deactivated at the end, still read with the session it held. Reported and fixed privately
> ([GHSA-24p6-3j68-4v2c](https://github.com/gjovanov/lgr/security/advisories/GHSA-24p6-3j68-4v2c)): fixed in
> `379b757e`, on production 37 seconds after the push, and published the same day.

**Where:** `PUT /org/:orgId/user/:userId` (the Users form's Active switch) and
`DELETE /org/:orgId/user/:userId` (the list's remove).

**What was wrong:** an administrator who switches a member off expects that person to be out. Two things kept them
in.

- **The session they hold.** A session is the person's and lasts a day. A change of role ends it (FR-26.9.4); neither
  way of switching a member off did. Only a new sign-in was refused. Until the token expired the person read and
  wrote in the org with the role they had.
- **The account itself, through the form's switch.** The remove records when the member was deactivated
  (`deactivatedAt`). The switch did not. Inactive with no deactivation date is the state of a registration still
  waiting for its first activation, and that state is the person's own to finish: a password reset activates the
  person and every membership of theirs that is waiting, and so does the activation mail. So a member switched off
  through the form asked for a reset link, used it, and was an active member again with the same role. The Users
  list showed them as active.

- **Who:** a person whose membership an administrator switched off. For the second part they need nothing but their
  own mailbox and the public reset endpoint.
- **Impact:** for up to a day, everything their role could read and write in that org. Through the form's switch,
  the same again for as long as nobody looked.
- **Why High:** an organization removes a person so that they no longer see or change its invoices, bank details,
  payroll and stock. The control it used did not do that.
- **Exposure on the day:** none. Read-only counts on production: 143 memberships, none switched off while the person
  behind it is active (the 40 inactive with no date are first registrations still waiting, in test organizations).
  No reset link had ever been asked for. 33 memberships were deactivated with a date, in a test copy of a shop and a
  field-test organization, and the audit trail holds no act of any of them after their deactivation.

### Fix

- The form's switch deactivates as the remove does: it records when. An administrator who switches the member on
  again clears the date, so the next switching off is told from this one.
- Both ways end the sessions the person holds (`endSessionsOf`, the person's `tokenVersion`, as a change of role
  does): at once on the pod that took the request, within the cache minute on the others. The counter is the
  person's, so they are signed out of their other orgs too and sign in again there (D-10).
- A membership still waiting for its first activation is unchanged: saving it with the switch off is no
  deactivation, and the person still finishes their activation.
- A sign-in to the org now answers a switched-off member "Account is disabled". It used to tell them to look for an
  activation link.
- Tests: `integration/identity-account.flow.test.ts`, 5 cases (by the switch and by the remove: deactivated, the
  held session refused, a used reset link and an activation mail give nothing back; switched on again; one of two
  orgs; still waiting). Four fail on the code before the fix. The whole suite on the commit: 8195 pass, 0 fail.
- Deployed as `v20261112-aff22c59d77f`. Field check on production's demo organization with one throwaway member,
  19 of 19: switched off by the form (inactive and dated; a new sign-in refused as disabled; the held session
  refused at once and on all six reads from 63 s on; a write refused), switched on again (active, no date, signs in;
  the old session stays refused), removed from the list (the same again; the held session answered once more from
  the other pod inside its cache minute, and was refused three seconds later and from then on). The member and its
  person were deleted again by exact id.
- An on-prem server gets it with the first server release cut after `379b757e`. Until then the first part holds
  there: a session outlives the deactivation by up to a day. The second needs a mailed reset link, which a server
  with no mail key never sends.
- Left by this fix and closed in #718: a membership switched off by any other way than those two routes (a script,
  a restore, an import) kept its session until the token expired, and a membership no person is linked to had no
  person whose sessions could be ended. The session check now reads the membership too. Neither case was live:
  every membership on production is linked to a person that is there.

## S-42 — A books organization's test copy held the books' and payroll's audit trail (Low, **fixed 2026-11-29**)

> Found on 2026-11-28 while checking the test copies' nightly sync against the books work (FR-25). Fixed in
> #989 and written up here once the fix, and the clean-up of the copies, were on production.

**Where:** the sync that keeps a test copy of a real organization (`packages/services/src/biz/org-clone/`,
run each night by `scripts/org-clone.ts`), for an organization that keeps its books in LGR.

**What was wrong:** a test copy never takes the books or the payroll (`BOOKS_NEVER_CLONED`), but it took
the organization's whole audit trail, and the trail's `accounting` and `payroll` lines are the books too.
They record the books imports, the shadow ledger's runs, the fiscal years, the posting rules, product
groups and contact links set up by script, the payroll imports, and each time someone opened a payroll
run's declaration. A copy's administrators read its whole trail, so they read those lines as well.

- **Who:** an administrator of a test copy (a role with `audit-log.view`). Anyone else reads a record's
  own history only, and the books' records were never in a copy.
- **Impact:** read-only. The lines carried counts (accounts, entries, lines, people imported), dates and
  periods, the fiscal years, the names of the imports and scripts, the payroll months, and for each
  declaration opened, who opened it, when, and the reason given, its content `[REDACTED]`. No amount, no
  person's name and no personal field was among them. Nothing stored was touched.
- **Why Low:** counts and dates, readable only by a copy's administrators. ⚠ It would not have stayed
  counts: a journal entry corrected by hand records the amounts it changed, and a group's cost override
  records the unit cost and the reason typed. Neither had happened yet.
- **Exposure:** a read-only count on production. The lines were in the copies from their first sync, on
  the night of 2026-11-09 (for one organization from its first books line, on 2026-11-13), until the
  clean-up on 2026-11-29. In that time 12 accounts could read a copy's whole trail:
  - 4 held the same right in the real organization throughout;
  - 2 held it until their membership of the real organization was switched off, while the copy's stayed
    on: a sync never changes access in a copy;
  - 4 never belonged to the real organization;
  - 2 were a field test's own accounts, for 12 minutes.

  Of the 8 that could read more in a copy than in the real organization, one person signed in to a copy
  4 times while the lines were there, with two accounts, and the field test's accounts signed in for the
  test. No sign-in of the other 4 is on record for that time; one copy's own record starts at its last
  reset, on 2026-11-16. Reading the trail is not itself logged, so whether anyone opened those lines is
  not known. The operator's temporary service accounts are left out of the count: they act for the
  operator, who reads the real trail anyway.

### Fix

- A copy of an organization that keeps its books leaves out every audit line of the `accounting` and
  `payroll` modules, whatever its entity (`org-clone/policy.ts#BOOKS_AUDIT_MODULES`). The rule goes by
  module, so a line those modules start writing later stays out by default. The rest of the trail is
  copied, and an organization that does not keep books is copied as before.
- One list (`booksParts`) drives the sync's filter, its "not copied, by design" line, the comparison, the
  leak scan and the clean-up.
- `scripts/org-clone.ts purge-books` takes out of a copy what an earlier sync copied of the books, since a
  sync never deletes. It deletes only copies, each found under the id its copy carries, never the test
  organization's own lines, and only on the count its dry run printed (`--expect`): on any other count it
  deletes nothing. The real organization keeps every line.
- Tests: `integration/org-clone.flow.test.ts`, 5 more: the copy leaves the lines out and copies the rest
  of the trail; an organization without books keeps its whole trail; the clean-up's guards and what it
  keeps; the command line; the policy functions. Breaking the fix fails them: with the copy taking every
  line, 3 fail; with the scan and the clean-up blind to the lines, 4 fail.
- Deployed as `v20261129-ef1f8ec287da`. The clean-up ran on production the same evening: a dry run, then
  one execute per copy on its count, removing 401 and 99 lines. The leak scan then found nothing, and both
  copies held no such line. Every sync since, nightly and after each day's import, has left them out (last
  read 2026-12-03).
