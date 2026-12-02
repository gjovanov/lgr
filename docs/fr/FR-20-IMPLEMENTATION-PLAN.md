# FR-20 — Implementation plan: architecture, implementation, migration

Spec: [`FR-20-offline-lan-master.md`](FR-20-offline-lan-master.md) · Brief:
[`FR-20-PROMPT.md`](FR-20-PROMPT.md) · Read against `lgr@ab0a446` (origin/master, 2026-10-19),
`roomler-ai@c9ccfba66` and `d71ad3cf4`, and `lgr-deploy@b2455d3`. `file:line` anchors refer to those
commits. They drift; treat them as anchors, not gospel.

**Revision 2 (2026-10-19).** This version incorporates an independent adversarial review of the first
draft. The review found 5 blockers and 18 major issues; all are addressed here and in the FR. **Part
G** lists what the review changed, decision by decision, as the brief asks: *"say so in a separate
section with the evidence"*.

**How to read this.**

| Part | What it covers |
|---|---|
| A | What gets built, and how the pieces talk |
| B | The order of the work, in pull-request-sized steps, each with a kill switch |
| C | How today's LGR, and regal, get there |
| D | What can go wrong |
| E | What is still undecided |
| F | The coverage: integration and e2e tiers, and the vmtest matrix on mars, zeus and jupiter, in roomler FR-61's shape |
| G | The decisions and requirements the review changed, with the evidence |

Requirement numbers (FR-20.N), acceptance numbers (AC N), decisions (D-N) and questions (QN) are
FR-20's.

---

## Summary

- **The shape.** One codebase, two server roles (`global`, `master`), and a desktop that can be bound
  to either.
  - Every org has one home that writes, and the home record fails closed.
  - A master's supervisor owns every way in and out.
  - A master mirrors its orgs to global over two outbound sockets, with a hash chain. Global tunnels
    remote users from the org's address (`regal-pz.lgrai.app`) back to the master, and serves
    read-only on lgrai.app's own origin while the master is offline.
- **Five new pieces:**

  | Piece | Language | Where |
  |---|---|---|
  | Supervisor: service host, ingresses, egress proxy, uplink, updater | Rust | `packages/server` |
  | Node services: home, replication, uplink server, tunnel, identity provider, relays, moves | TS | `packages/node` |
  | Versioned migrations runner | TS | `packages/migrations` |
  | Loopback proxy and pinned trust | Rust | the desktop shell |
  | Field lanes | bash | `lgr-deploy/vmtest` |

- **Phases** (FR-20 §9):

  | Phase | Delivers |
  |---|---|
  | P0a | Fixes and hardening the cloud needs anyway, including lgrai.app made safe to have subdomains |
  | P0b | Foundations, with no behaviour change on global |
  | P1 | A shop that runs with no internet at all |
  | P2 | Licensed, updated and signed into through lgrai.app |
  | P3 | regal-pz on-prem, with a live mirror and remote access |
  | P4 | Options, only on field evidence |

- **Coverage (Part F)** has three tiers:
  1. integration in CI, including a two-node harness with a chaos proxy;
  2. Playwright e2e;
  3. a field matrix on throwaway instances on **zeus** (shop LANs), **mars** (a throwaway global, the
     remote user, the corporate proxy) and **jupiter** (the second and the "lost" shop, in announced
     windows only).
- **Effort, roughly:** 42–53 person-weeks, of which 11–15 are coverage. That is about **22–28
  calendar weeks** across four parallel lanes plus ops (B.8). The supervisor, the tunnel and the
  first run of the host layer carry the most uncertainty.
- **The owner's answers (FR-20 §12, 2026-10-20):**

  | Question | Answer |
  |---|---|
  | Q1 thin locals | Yes: D-3 stands |
  | Q2 read-only lgrai.app while the master is offline | Yes: D-5 stands |
  | Q7 the address | `<org slug>.lgrai.app` (D-13). It adds P0a-8, which makes lgrai.app safe to have subdomains |
  | Q3, Q5, Q8, Q10, Q11 (before the regal move) | As recommended: regal-pz first and alone; the accountant in writing; НАП queried now; one system on the A3 at a time; 24 h + attestation |
  | Q4 licence | Confirmed 2026-10-25 as proposed (FR-20.55); built in P2-3b |
  | Q6 macOS installer certificate, Q9 jupiter windows and the anchor master | Open. They block only the macOS server, and T-7/T-8 |

---

## Part A — Architecture

### A.1 Topology

```mermaid
flowchart LR
  subgraph Internet
    RU[Remote user's browser]
  end

  subgraph GLOBAL["Global — lgrai.app (k8s, multi-tenant)"]
    ING[Ingress<br/>lgrai.app · *.lgrai.app]
    API_G["lgr API pods<br/>role=global"]
    MDB_G[(MongoDB rs0<br/>cloud orgs + mirrors)]
    ING --> API_G --> MDB_G
  end

  subgraph SHOP["Shop LAN — regal-pz"]
    subgraph M["Master PC — LGR Server (OS service)"]
      SUP["lgr-server supervisor (Rust)<br/>LAN TLS · tunnel · console · egress · uplink"]
      API_M[lgr API, role=master<br/>loopback only]
      MDB_M[(mongod rs0<br/>loopback only)]
      SUP -- "front port + control socket" --> API_M --> MDB_M
    end
    D1[Till 1 — LGR Desktop<br/>loopback proxy + bridge]
    D2[Office PC — LGR Desktop]
    FU1[[Eltrade A3 ФУ]]
    D1 -- serial --- FU1
    D1 & D2 -- "HTTPS :4443, pinned TLS<br/>+ desktop token" --> SUP
  end

  SUP == "uplink ×2 (outbound WSS :443)<br/>interactive: control + tunnel<br/>bulk: pages + blobs (paced)" ==> ING
  RU -- "https://regal-pz.lgrai.app" --> ING
  FU1 -. "own data SIM" .-> NRA[(НАП)]
```

- **The shop's tills never talk to the internet.** The master's supervisor is the only thing in the
  shop that does, and only outbound.
- **The API never faces the LAN or the internet.** Every request reaches it through the supervisor,
  stamped with where it came from (FR-20.16, D-15).
- **Global holds the mirror in its own MongoDB.** A mirrored org's documents are written only by the
  mirror applier, and a Mongoose-level guard refuses every other write (FR-20.4).

### A.2 Components and where they run

| Component | Runs on | Language | Responsibility | New / changed |
|---|---|---|---|---|
| `lgr` API, role `global` | global pods | TS | Today's app, plus: home gate (by effect) and Mongoose write guard, node registry, uplink server, mirror applier, tunnel router, IdP, relays, move orchestrator, read-only mode | changed |
| `lgr` API, role `master` | master | TS | Today's app, plus: source-aware request handling (LAN / tunnel / console stamps), setup, local credentials, tailer + journal + page builder, outbox worker, identity-feed apply, licence check, restore lock | changed |
| `packages/node` | both | TS | The role-specific modules above, mounted from `unified.ts` | new |
| `packages/migrations` | both | TS | Versioned, idempotent migrations run at start, filtered by home | new |
| `lgr-server` supervisor | master | Rust | Service host; supervises `mongod` and the API (Job Object / process group); **all ingresses** (LAN TLS with the CA key, tunnel, console); **egress proxy**; uplink (both sockets, machine proxy/PAC, OS trust, pacing); DNS-SD advert + clone detection; journal high-water mark outside the DB; IPC; diagnostics | new |
| `lgr-server-update` helper | master | Rust (same binary, `update-helper`) | The only privileged piece. It downloads and verifies a release itself, installs it into a versioned directory, switches the pointer, and confirms the service is up. | new |
| `mongod` 7.0 | master | — | Single-node replica set on loopback, auth on, replicated collections created explicitly | bundled |
| LGR Desktop shell | workstations | Rust | Today's shell, plus: server kind `master`, discovery by nodeId, one pinned trust client (including presence and the updater), loopback proxy, re-point with identity kept | changed |
| `desktop-ui` | workstations | Vue | Onboarding gains *"a server on this network"* and *"this computer"*, with six-word confirmation; the Overview shows the server's cloud link | changed |
| `portal-ui` / `ui-shell` | both | Vue | Servers page, move and promotion wizards, sys-admin Nodes page, master status page, setup console, *"Sign in with LGR"*, local sign-in and PIN pad, **On-prem credentials** under the account, read-only banner | changed |
| `lgr-deploy` | global infra | YAML | `*.lgrai.app` DNS record, wildcard certificate and ingress rule for org addresses; WebSocket timeouts; three new sealed secrets; vmtest lanes | changed |

### A.3 Process model of a master

```
┌───────────────────────────── LGR Server (one OS service) ──────────────────────────────┐
│ lgr-server supervisor (NT SERVICE\LGRServer · lgr · _lgr — never SYSTEM/root)          │
│  ingresses — the only sockets reachable from outside the process tree:                 │
│    · LAN      0.0.0.0:4443  TLS (master CA; the key stays here) · paired-desktop token │
│    · tunnel   streams from the uplink (no socket of its own)                           │
│    · console  127.0.0.1:<setup port> · only while setupComplete=false · one-time token │
│    every ingress: strip X-LGR-* → stamp source + client IP + front secret → the API    │
│  egress proxy  127.0.0.1:<egress port> (CONNECT; machine proxy/PAC; OS roots exported) │
│  uplink        interactive WSS ─► global :443 (control + tunnel)                       │
│                bulk WSS ────────► global :443 (pages + blobs; paced)                   │
│  DNS-SD        _lgr-server._tcp {nodeId, name, fp, bootNonce}  (also: clone detection) │
│  high-water    keys/journal-hw (outside the DB): last journal seq + chain hash per org │
│  IPC           \\.\pipe\lgr-server | /run/lgr/lgr-server.sock (NDJSON; CLI + desktop) │
│  children, in a Job Object / process group:                                           │
│   ├─ mongod --replSet rs0 --bind_ip 127.0.0.1 --port <chosen at install> --auth ...    │
│   └─ lgr-api (Bun baseline build)                                                      │
│        HTTP 127.0.0.1:<front port> — the supervisor only (front secret + Host list);   │
│          Elysia's own server, so WebSockets work                                       │
│        control socket (AF_UNIX / named pipe) — supervisor only: pages, status, stop    │
└────────────────────────────────────────────────────────────────────────────────────────┘
lgr-server-update (SYSTEM/root): idle; woken over IPC; resolves, downloads and verifies the
release itself; installs to versions/<v>/; switches the `current` pointer; confirms the service.
```

- **Start order** (FR-20.11):
  1. `mongod`, then wait for its port;
  2. idempotent `rs.initiate`, and on first boot the SCRAM user;
  3. **create every replicated collection** with pre/post images (FR-20.15);
  4. compare the database's journal head with the outside high-water mark (FR-20.51);
  5. `lgr-api migrate` (FR-20.19);
  6. `lgr-api serve`;
  7. the ingresses;
  8. the uplink, if linked;
  9. the DNS-SD advert.
- **Stop order** (FR-20.23):
  1. close the ingresses and drain the uplink;
  2. `stop` over the control socket (the API waits for an in-flight fiscal command, then exits);
  3. `mongod` via `db.shutdownServer()`;
  4. the supervisor exits 0.

  The service's pre-shutdown timeout covers a fiscal command.
- **Exit codes**, adapted from roomler `src/watchdog.rs`:

  | Code | Meaning | Service manager |
  |---|---|---|
  | 0 | normal stop | — |
  | 2 | stall, must come back | restarts |
  | 7 | the installation is unusable: keys missing, data directory unreadable | does not restart; an alarm |
  | 8 | already running | does not restart |
  | 9 | restart requested | restarts |

  ⚠ **A revocation is not an exit.** Close code 4403 stops the uplink only, and the shop keeps
  selling (FR-20.94).
- **Health.** `GET /api/health` (`portal-api/src/api.ts:124`) plus the control socket's `status`:
  schedulers, journal lag, outbox depth, fiscal state, `posOpen` and `fiscalInFlight` (the updater
  defers on them), and the restore lock.

### A.4 Process model of a desktop bound to a master

```
LGR Desktop (per OS user, Tauri 2)
  shell
   ├─ trust.rs   ONE HTTP client; per-server policy: OS store (lgrai.app) | pinned master CA
   │             used by enroll, token, presence (today presence.rs:115 builds its own),
   │             the bridge, the proxy, AND the updater (today tauri_plugin_updater's own client,
   │             install.rs:371,391-397, which would never trust a master's CA)
   ├─ proxy.rs   127.0.0.1:<stable port> ──pinned TLS──► master:4443
   │             · per-launch secret (cookie set by /__lgr/boot#<secret>)
   │             · Host must be 127.0.0.1:<port>; Origin checked
   │             · adds X-LGR-Desktop-Token (15-min desktop token)
   │             · forwards WebSocket upgrades
   │             · on a re-point: clears the webview storage for this origin
   ├─ discovery  finds the master by nodeId: last address → DNS-SD (DnsServiceBrowse on Windows)
   │             → <host>.local → ask; the pin is checked whichever way it was found
   ├─ bridge.rs  COM port ◄──► wss://master:4443/ws/fiscal-bridge  (via trust.rs)
   └─ windows    main (Overview, Settings…) · lgr-web → http://127.0.0.1:<port>/<startPath>
```

- **A desktop registered to lgrai.app** keeps loading `https://lgrai.app` directly. The proxy is used
  only for a master.
- **A desktop on the master PC itself** pairs through the LAN ingress on `127.0.0.1:4443`, with the
  same pin and the same rules.

### A.5 Data

#### A.5.1 New collections and fields

**Collections:**

| Collection | Lives on | Key fields | Indexes |
|---|---|---|---|
| `org_homes` | global + master | `orgId`, `home` (`'global'` \| nodeId), `epoch`, `state` (`active`\|`freezing`\|`frozen`\|`fenced`\|`hold`), `since`, `changedBy` | unique `orgId` |
| `nodes` | global | `_id` = nodeId, `name`, `installationId`, `publicKey`, `keyEpoch`, `orgIds[]`, `linkLevel`, `status`, `ephemeral`, `versions{app,protocol,schema,supto}`, `os`, `lastSeenAt`, `presence{ip,clockSkewMs}`, enrolment/revocation fields | `{orgIds:1,status:1}`; unique `installationId` (partial: active) |
| `org_addresses` | global | `label` (the org's slug when issued), `orgId`, `state` (`requested`\|`active`\|`retired`), `approvedBy`, `approvedAt`, `retiredAt` | unique `label` (retired labels stay, so none is ever reissued); `{orgId, state}` |
| `node_enrollment_codes`, `node_enrollment_keys`, `node_enrollment_key_uses` | global | as FR-14.19's desktop equivalents; keys are reusable, gated by `ephemeralKeysEnabled` | as the desktop equivalents |
| `node_presence` | global | `nodeId`, `podId`, `channel`, `connectedAt`, `heartbeatAt` | unique `{nodeId, channel}`; TTL on `heartbeatAt` |
| `node_assertions` | global | `nodeId`, `jti`, `at` | unique `{nodeId, jti}`; TTL 5 min |
| `mirror_state` | global | `nodeId`, `orgId`, `epoch`, `instanceEpoch`, `journalEpoch`, `watermark`, `chainHash`, `fenceCutoff`, `lastPageAt`, `lagMs` | unique `orgId` |
| `mirror_blobs` | global | `orgId`, `sha256`, `size`, `state` (`wanted`\|`partial`\|`ok`), `offset` | unique `{orgId, sha256}` |
| `mirror_dead_letters` | global | `orgId`, `nodeId`, `coll`, `docId`, `reason`, `page`, `at`, `status` | `{orgId, status}` |
| `org_moves` | global | `orgId`, `kind` (`to_master`\|`to_global`\|`promote`), `state`, `from`, `to`, `epochFrom/To`, `startedBy`, `evidence{attestation, silenceSince}`, `steps[{name,at,ok,detail}]` | `{orgId, state}` |
| `idp_codes` | global | `codeHash`, `nodeId`, `identityId`, `redirectUri`, `codeChallenge`, `expiresAt` (60 s), `usedAt` | unique `codeHash`; TTL |
| `onprem_credentials` | global | `identityId`, `orgId`, `kind` (`password`\|`pin`), `verifier` (argon2id), `setAt`, `deliveredTo[{nodeId, at}]` | unique `{identityId, orgId, kind}` |
| `_migrations` | every node | `_id` = migration id, `appliedAt`, `durationMs`, `appVersion`, `checksum` | — |
| `repl_engine` | master | singleton: tailer lease holder, heartbeat, resume token, `journalEpoch`, lag | — |
| `repl_orgs` | master | `orgId`, `enabled`, `seq`, `chainHash`, `tombstoneFloor`, `seededAt` | unique `orgId` |
| `repl_journal` | master | `orgId`, `coll`, `docId`, `seq`, `op` (`upsert`\|`delete`), `changedFields[]`, `clusterTime` | unique `{orgId, coll, docId}`; `{orgId, seq}`; `{coll, docId}` |
| `node_instance` | master | singleton: `instanceEpoch`, `createdAt`, `restoreLock{series[], since, reason}` | — |
| `local_credentials` | master | `identityId`, `kind`, `verifier`, `tvAtSet`, `failures`, `nextAttemptAt` (backoff) | unique `{identityId, kind}` |
| `outbox` | master | `_id` = a deterministic id (e.g. `digest:<orgId>:<date>`), `orgId`, `kind`, `payload`, `state`, `attempts`, `nextAt`, `lastError`, `doneAt` | `{state, nextAt}` |
| `entitlements` | master | `orgId`, `jws`, `plan`, `apps[]`, `desktops`, `expiresAt`, `verifiedAt` | unique `orgId` |
| `desktop_releases` | master | `version`, `channel`, `files[{name, sha256, path}]`, `fetchedAt` | unique `version` |

**Fields added to existing documents:**

| Where | Field | Why |
|---|---|---|
| `Org` (global copy) | `homeEpochHighWater` | the second home record (FR-20.3) |
| `POSSession`, `POSTransaction`, `Invoice`, `Invoice.payments[]` | `clientKey`, `requestHash` | FR-20.37: the idempotency key lives on the document; unique `{orgId, clientKey}` per collection |
| `POSTransaction` | `fiscal{state: pending\|printed\|failed, receiptNo, printedAt}` | FR-20.37 |
| `File` | `sha256` | where it is missing; `DocFile.currentChecksum` already exists |
| `BackgroundTask` | `owner{process, pod, heartbeatAt}` | FR-20.23 |

**Not created:** a band collection, a conflicts collection, a projections outbox, an `idempotency_keys`
table. One writer needs none of them, and idempotency keys live on documents.

**Never in an FR-13 bundle:** `org_homes`, `mirror_*`, `org_moves`, `repl_*`, `outbox`,
`local_credentials`, `node_instance`, `entitlements` (FR-20.3). `tenantCollections()`
(`backup-bundle.service.ts:62-79`) gains this exclusion list, and a test lists every model with an
`orgId` and asserts each is classified.

#### A.5.2 Every existing collection, classified

There are 70 models in 67 files (`packages/db/src/models/`; CLAUDE.md's "83" is stale).

| Class | Meaning |
|---|---|
| **R** (replicated) | Written on the home; the mirror applies the whole document. A document with no `orgId` is never journaled. |
| **S** (split) | Fields have owners, on dotted leaf paths; the master projects each page to the home-owned ones, and the mirror applies only those. |
| **N** (node-local) | Never leaves the node that wrote it. |
| **G** (global-only) | Belongs to people or to everyone. A master holds a sanitised cache and never writes it. |

**Del** is how the app deletes rows today: `H` hard deletes (tombstones needed), `S` soft deletes
only, `TTL` a TTL index, `—` never deleted. **⚠** marks a unique index that does not include `orgId`.

| # | Model → collection | Class | Del | Notes |
|---|---|---|---|---|
| 1 | Org → `orgs` | **S** | — | Home owns company data and `settings.{baseCurrency, fiscalYearStart, dateFormat, timezone, locale, taxConfig, payroll, inventory, accounting, modules, dailyDigest, backup, desktop}`. Global owns ⚠`slug`, `subscription.*` and `settings.integrations.*`, plus `homeEpochHighWater` on its own copy. **Applied by `{_id}`**: `_id` is the org id, and Org has no `orgId` field. |
| 2 | OrgLogo → `orglogos` | R | H | Image bytes in Mongo. |
| 3 | OrgApp → `orgapps` | R | — | Inserted by a GET today (FR-20.6). |
| 4 | User → `users` | **S** | — | Home owns the membership (role, permissions, permissionSetIds, operatorCode, position, roleHistory, isActive, preferences, avatar). `identityId` is applied only where global sanctioned it (FR-20.63). Email and names come from the identity feed. `password` and `oauthProviders` are never on a master. `lastLoginAt` is node-local. |
| 5 | Identity → `identities` | G | — | ⚠`email`, ⚠ provider link. A master caches `{iid, email, names, tv, active}`, with no hash. |
| 6 | AuthToken → `auth_tokens` | G | TTL | Password-reset hashes. |
| 7 | PermissionSet → `permissionsets` | R | H | |
| 8 | Invite → `invites` | G | S | ⚠`code` (a bearer credential). For an on-prem org, see A.6.8. |
| 9 | Code → `codes` | N | TTL/H | Activation codes, in clear. |
| 10 | OAuthHandoff | N | TTL | |
| 11 | LoginThrottle | N | TTL/H | |
| 12 | OAuthPendingRegistration | N | TTL | |
| 13 | EmailLog | N | H (365 d) | `body` holds raw reset links. |
| 14 | DigestRun | N | — | Claim lock. |
| 15 | BackupRun | N | — | Claim lock. |
| 16 | RestoreRun | N | — | |
| 17 | ArchiveUnit | R | — | Relative paths (FR-20.24); bytes travel as blobs. |
| 18 | AuditLog | R | — | Append-only; gains `via` (FR-20.48). |
| 19 | File | R | H | `storagePath` becomes relative; `sha256` added. |
| 20 | DocFile | R | H | `currentPath` becomes relative; large working fields. |
| 21 | Notification | N | — | No production writer today. |
| 22 | BackgroundTask | N | TTL | Gains an owner and a heartbeat. |
| 23 | Tag | R | H | Auto-inserted on product and warehouse save. |
| 24 | Journal | R | S | |
| 25 | Account | R | H | `balance` is a derived cache (`accounting.service.ts:111,148` vs `journal.controller.ts:226,249`), mirrored as is. |
| 26 | FiscalYear | R | H | Auto-created. |
| 27 | FiscalPeriod | R | H | Auto-created (`insertMany`). |
| 28 | JournalEntry | R | H (draft) | Auto-JEs from the event bus. |
| 29 | FixedAsset | R | H | |
| 30 | BankAccount | R | H | |
| 31 | BankReconciliation | R | H | |
| 32 | TaxReturn | R | H | |
| 33 | ExchangeRate | R | H | Org rows only. `orgId:null` system rows are never journaled; they are G, fed as reference data. |
| 34 | PaymentTerm | R | S | |
| 35 | FiscalPosition | R | S | |
| 36 | Contact | R | S | `*Lower` mirrors travel as data. |
| 37 | Invoice | R | H (draft) | Gains `clientKey`; derived payment fields travel as data; **issued invoices are immutable on every path** (FR-20.51). |
| 38 | Order (ORDO) | R | H (draft) | |
| 39 | InternalOrder (ORDI) | R | H (draft) | |
| 40 | Reservation (RES) | R | — | |
| 41 | SupplierProductAlias | R | — | `hits` uses `$inc`. |
| 42 | PaymentOrder | R | H | |
| 43 | CashOrder | R | H | |
| 44 | Product | R | S (scripts: H) | `seed-products --clean` re-inserts the catalog under new `_id`s. |
| 45 | Warehouse | R | S | |
| 46 | StockLevel | R (derived) | — (scripts: H) | Cannot be recomputed from movements; travels as data, so the mirror needs no projections. |
| 47 | StockMovement | R | — | `SM-` numbers come from a scan on the home. |
| 48 | InventoryCount | R | H | |
| 49 | PriceList | R | S | |
| 50 | CostLayer | R (derived) | — | Path-dependent; travels as data. |
| 51 | ProductCategory | R | S | |
| 52 | StockLocation | R | S | |
| 53 | OperationType | R | S | |
| 54 | StockLot | R | S | |
| 55 | DinCatalog → `din_catalog` | G | — | ⚠`din`. Fed to masters (FR-20.87). |
| 56 | Employee | R | S | |
| 57 | PayrollRun | R | H (draft) | |
| 58 | Payslip | R | H | |
| 59 | Timesheet | R | H | |
| 60 | POSSession | R | — | Gains `clientKey`; totals use `$inc`. |
| 61 | POSTransaction | R | — | Carries `unpNumber` (`pos.controller.ts:619`), `clientKey` and `fiscal.state`; immutable once completed. |
| 62 | POSPaymentMethod | R | S | |
| 63 | FiscalDevice | **S** | S | Home owns the configuration. Node-local: `status`, `lastCommunicationAt`. |
| 64 | Workstation | R | S | Прил. 29 т. 18.9 nomenclature. |
| 65 | Desktop | **S** | H (ephemeral) | Home owns the registry (name, status, assignment, versions, capabilities, publicKey). Node-local: `lastSeenAt`, `lastPresence`. The registry moves with the org, so desktops keep their ids. |
| 66 | DesktopEnrollmentCode | N | TTL | ⚠`codeHash`. Revoked by a move. |
| 67 | DesktopEnrollmentKey | N | S | ⚠`keyHash`. Revoked by a move. |
| 68 | DesktopEnrollmentKeyUse | N | — | |
| 69 | DesktopAssertion | N | TTL | ⚠`{desktopId, jti}`. |
| 70 | Sequence | R (derived) | — | Counters plus `displayPrefix`; they move with the org (FR-20.46). |

**Totals: 48 R, 4 S, 4 G, 14 N.**

#### A.5.3 The generated metadata, and the rule that forces a decision

`packages/node/src/replication/meta.generated.ts` is produced by `bun run gen:replication-meta`. It
loads every model and reads a **required** schema option, either
`schema.set('replication', { class: 'R' })` or `{ class: 'S', home: [...], global: [...],
node: [...] }`. The lists are **dotted leaf paths**.

A snapshot test (`unit/replication-meta.test.ts`) fails on any of these:
- a model without the option;
- a generated entry that differs from the committed file;
- an `S` model whose lists do not give **every leaf path exactly one owner**. Nested ownership is the
  point: `Org.settings` is the home's, while `Org.settings.integrations` is global's.

The same metadata drives the bundle exclusions (A.5.1) and the explicit creation of collections at
boot (FR-20.15).

### A.6 Protocols

Every node-to-node message carries `v`. Every message about an org carries `orgId` and `epoch`.
Messages are JSON on the interactive socket and BSON frames on the bulk socket.

#### A.6.1 Pairing (desktop ↔ master)

FR-14.19 / FR-14.20, served by the master, with these deltas:
1. **The code's QR and deep link carry `fp`,** the SHA-256 of the master CA's SPKI:
   `lgr://enroll?server=https://192.168.1.10:4443&code=XXXX-XXXX&fp=sha256:…`.
2. **The first connection is pinned to `fp`** (`trust.rs`). A typed code is confirmed with **six
   words** derived from `fp`, at least 66 bits. They are shown on the master's Desktops page and on
   the desktop. The fingerprint is broadcast in DNS-SD, so a 32-bit comparison could be ground in
   hours (FR-20.29).
3. **DNS-SD TXT** carries `{nodeId, name, fp, bootNonce}`. It is informational, and also used for
   clone detection.
4. **Enrollment answers as today,** plus `{serverKind: 'master', nodeId, caPem}`. The shell stores
   `caPem` beside its registration.

#### A.6.2 Node registration (master ↔ global)

```
admin on lgrai.app ── POST /api/org/:orgId/nodes/enrollment-codes ──▶ global
                      ◀── { code: "XXXX-XXXX", expiresAt (10 min), qr }
setup on the master ── POST /api/node/v1/enroll
                      { code, installationId, name, os, versions, publicKey (Ed25519) }
                      ◀── { nodeId, orgId, orgSlug, linkLevel, serverTime }
```

- **The code.** It follows FR-14.19 and `desktop.service.ts:45-77,189-206`, and is minted by an
  `admin.settings` holder. A second org on the same master needs a second code from that org's
  admin.
- **Ephemeral node keys,** for the vmtest lanes: reusable, gated by `ephemeralKeysEnabled`, every use
  recorded. Ephemeral nodes are reaped after **24 h** of silence, longer than any WAN-cut cell
  (FR-20.113).
- **Tokens.** `POST /api/node/v1/token` takes an EdDSA client assertion `{sub, aud, iat, exp ≤ iat +
  60, jti}` and returns a 15-minute token `{nodeId, keyEpoch, aud: 'lgr-node'}`.
  - It is signed with **`NODE_TOKEN_SECRET`**, which is fatal-if-missing in production
    (`config/src/index.ts:126-151`).
  - `node_assertions` refuses a replayed `jti`.
  - The node row is re-read on every token, connection and page.
- **Global's IdP and licence public keys are built into the signed package** (FR-20.39, FR-20.55).
  They are never learned at registration.

#### A.6.3 The uplink

Two sockets: `wss://lgrai.app/api/node/v1/uplink?ch=interactive` and `…?ch=bulk`. The URL carries no
credential. The master's first frame:

```jsonc
{ "t": "hello", "v": 1, "ch": "interactive",
  "token": "<node access token>",
  "versions": { "app": "2026.11.3", "protocol": 1, "schema": 412, "supto": "1.4" },
  "instanceEpoch": "b3f…", "journalEpoch": 2, "bootNonce": "9c1…",
  "orgs": [ { "orgId": "6a5d…", "epoch": 3, "journalHead": 184233, "chainHash": "…",
              "tailerHealthy": true, "restoreLock": false } ],
  "clock": "2026-11-04T08:12:03.117Z" }
```

Global's reply:

```jsonc
{ "t": "welcome", "serverTime": "…", "minMasterVersion": "2026.10.0",
  "orgs": [ { "orgId": "6a5d…", "homeEpoch": 3, "state": "active",
              "mirror": { "instanceEpoch": "b3f…", "journalEpoch": 2,
                          "watermark": 184101, "chainHash": "…" },
              "linkLevel": "full", "entitlements": "<signed JWS>" } ] }
```

- **Refusals never stop the shop** (FR-20.52, FR-20.94):

  | Signal | What happens |
  |---|---|
  | 4401 unauthenticated | the uplink retries with backoff |
  | 4403 revoked | the uplink stops; a banner; **the supervisor keeps running** |
  | `master_outdated` (control message) | replication and the tunnel stop; the interactive socket stays open for updates |
  | `home_epoch_stale {orgId, fenceCutoff}` (control message) | that org fences (FR-20.8) |
  | 4429 | slow down |

- **A second connection from the same nodeId** while one is live: global accepts neither socket's
  pages or tunnel traffic, sends `clone-alarm` to both, and raises an alarm (FR-20.8, FR-20.51).
- **Liveness:** `{t:'ping'}` every 30 s on each socket; dead after 75 s without a frame.
- **Backoff:** full jitter, 1 s → 5 min, honouring `Retry-After`.
- **Proxy and trust, resolved by the supervisor as the service** (FR-20.53):
  - **Windows:** WinHTTP's machine settings (`WinHttpGetDefaultProxyConfiguration`), WPAD, and
    `WinHttpGetProxyForUrl` with auto-detect, under the service account. A user-scoped call such as
    `WinHttpGetIEProxyConfigForCurrentUser` reads a virtual service account's empty settings.
  - **macOS:** CFNetwork system proxies.
  - **Linux:** `/etc/environment` and the systemd unit environment, then a configured PAC URL.
  - **Everywhere:** an explicit proxy or PAC URL from setup; proxy authentication by Negotiate with
    the machine account, or by stored credentials.
  - **Trust:** rustls with the platform verifier.
- **Pacing.** The bulk socket backs off when the interactive socket's RTT rises above its baseline,
  and holds to about 70 % of the measured upstream (FR-20.52).

#### A.6.4 Replication (bulk socket)

```
master (API builds, supervisor sends)                    global
  page {orgId, epoch, instanceEpoch, journalEpoch,
        fromSeq, toSeq, prevHash, chainHash, rows[]}
        BSON, zstd  ───────────────────────────────────▶  txn:
                                                            check home/epoch/instanceEpoch/journalEpoch
                                                            check prevHash == mirror.chainHash
                                                            per row:
                                                              Org     → updateOne({_id: orgId}, {$set: homeFields})
                                                              R       → replaceOne({_id, orgId}, doc, {upsert})
                                                              S       → updateOne({_id, orgId}, {$set: homeFields}, {upsert})
                                                              delete  → deleteOne({_id, orgId})
                                                            unique-key collision → delete the stale mirror
                                                              doc (same org) + insert + queue resend{coll, ids}
                                                            User.identityId only if sanctioned
                                                            mirror_state.{watermark, chainHash} = page's (last)
  ack {orgId, watermark, chainHash} / resend {coll, ids}  ◀──  commit
```

- **Building a page.** The API builds it over the control socket: `page {org, after, limit}`
  returns BSON. The supervisor sends it.
  - Each row is read **when the page is built** (the latest state) and **projected to home-owned
    fields** for split documents.
  - The chain hash covers each row's `(seq, coll, docId, op, sha256(doc))`.
- **Size:** at most 1,000 rows or 4 MB per page. One page is in flight per org, with up to 4 orgs
  pipelined per master.
- **`nack` reasons:**

  | Reason | Meaning, and what follows |
  |---|---|
  | `home_epoch_stale` | the master fences |
  | `instance_epoch_changed` or `chain_mismatch` | the restored-master flow, A.7.5 |
  | `journal_epoch_changed` | a reconcile, FR-20.70 |
  | `isolation` | stop and alarm |

- **Files** go through the lane `blob-have {sha256[]}` → `blob-want {sha256[]}` (computed **per
  org**) → `blob-chunk {sha256, offset, bytes}`:
  - 1 MB chunks, resumable from global's offset;
  - stored at `<UPLOAD_DIR>/<orgId>/blobs/<sha256>` and recorded in `mirror_blobs`;
  - global serves a mirrored org's file by `(orgId, sha256)`, never by the row's path;
  - every path in a page must be a valid relative path, or the page is refused (FR-20.66).
- **History loss on the master.** `ChangeStreamHistoryLost` bumps `journalEpoch` and re-journals
  every document with a new seq (an upsert). Global answers the new journal epoch's first page with
  `journal_epoch_changed`, and a reconcile (digests per collection) runs before pages flow again.

#### A.6.5 The tunnel (interactive socket)

```jsonc
{ "t": "req",  "sid": 17, "method": "POST", "path": "/api/org/6a5d…/invoices",
  "headers": [["content-type","application/json"], …],      // hop-by-hop and X-LGR-* stripped by global
  "client": { "ip": "93.152.x.x" }, "epoch": 3 }
{ "t": "data", "sid": 17, "b": <binary ≤ 64 KB> }
{ "t": "end",  "sid": 17 }
{ "t": "res",  "sid": 17, "status": 201, "headers": [...] }
{ "t": "window", "sid": 17, "bytes": 262144 }
{ "t": "reset", "sid": 17, "code": "idle" | "too_large" | "home_epoch_stale" }
{ "t": "ws-open", "sid": 19, "path": "/ws/tasks", "headers": [...] }
{ "t": "ws-msg",  "sid": 19, "b": …, "binary": false }
```

- **On the master,** a stream enters the **tunnel ingress**.
  - The supervisor strips `X-LGR-*` again, stamps `source=tunnel`, the client IP and the front
    secret, and proxies to the API's front port.
  - The API answers `/internal/*`, `/api/setup/*` and local-credential sign-in with 404 for a
    `tunnel` request.
  - The desktop-credential gate applies only to `source=lan`.
- **Limits:**
  - 64 concurrent streams per master;
  - bodies up to the app's upload limit;
  - idle measured on bytes, 120 s;
  - long reports and exports run as background jobs (the FR-12 pattern).
- **Global's router:**
  - `Host: <slug>.lgrai.app` → `org_addresses` (active) → the org → its home node (`org_homes`) →
    the pod holding that node's interactive socket (`node_presence`, with a heartbeat), forwarded
    pod-to-pod with an internal token if needed;
  - an unknown label, a retired one and a cloud org's slug get the same answer, so the router is no
    slug oracle;
  - **the edge filter** (FR-20.78): a request with neither a session cookie nor a bearer token
    reaches the master only for static UI GETs outside `/api/`, `/api/auth/idp/*` and WebSocket
    upgrades; anything else gets 401 from global; anonymous requests are rate-limited per address
    and per client IP;
  - a `Domain=` attribute is stripped from every `Set-Cookie`;
  - global never issues its own token or cookie on an org address (FR-20.75).

#### A.6.6 "Sign in with LGR", and local credentials

```
browser / desktop     master                          global (lgrai.app)
  │ GET /auth/login ─▶ │
  │ ◀── "Sign in with LGR"
  │ ── GET /idp/authorize?client_id=<nodeId>&redirect_uri&state&code_challenge (S256) ──▶
  │                    │                    existing sign-in UI on lgrai.app's origin,
  │                    │                    then the membership among the node's orgs
  │ ◀── 302 redirect_uri?code&state   (desktop: lgr://login via the system browser, FR-14.14)
  │ POST /auth/idp/redeem {code, verifier} ─▶ │
  │                    │ ctl: idp-redeem ──────────────▶ │ code: 60 s, single use, bound to
  │                    │                                 │ nodeId + redirect + challenge
  │                    │ ◀── assertion: JWS(EdDSA, IDP key)
  │                    │     {iss:"lgrai.app", aud:nodeId, sub:iid, email, tv, amr, exp:+5 min}
  │                    │ verify (IDP key built into the package) → User{identityId: iid, orgId}
  │                    │ → master session (master JWT_SECRET; __Host- cookie on a node host)
  │ ◀── { token, user, org }  (the shape of /auth/login)
```

- **`redirect_uri`** must be one the node registered: the address of each org it is home for
  (`https://<slug>.lgrai.app/auth/idp/callback`), and `lgr://login`.
- **The authorize page is an SPA page on lgrai.app** that reads the person's session from the tab
  (bearer). The navigation from an org's address is same-site, and lgrai.app ignores its cookies
  on same-site requests (P0a-8), so a cookie-based authorize endpoint would never see a session.
- **Local credentials are set on lgrai.app,** under *Account → On-prem servers*.
  - Global refuses a password equal to the person's global password (checked against the global
    hash at set time).
  - It stores an argon2id verifier in `onprem_credentials`, and delivers it **sealed to the node
    key**: `cred-sync`, in the move bundle, and after any change.
  - The master stores the verifier in `local_credentials`.
  - Local sign-in is accepted on `source=lan|console` only, with backoff (FR-20.40).

#### A.6.7 Control messages (interactive socket)

| Message | Direction | Purpose |
|---|---|---|
| `health {…}` | m → g | Every 60 s: versions, disk, `mongod`, oplog window, journal lag per org, last backup, desktops online, fiscal device states, restore lock. |
| `entitlements {orgId, jws}` | g → m | On change and daily; verified against the built-in licence key. |
| `identity-changes {cursor, items[]}` | g → m | `{iid, email, firstName, lastName, tv, active}` for members; the master updates its copies and ends sessions. |
| `cred-sync {identityId, orgId, kind, sealed}` | g → m | Local-credential verifiers, sealed to the node key (FR-20.40). |
| `idp-redeem` / `idp-assertion` | m ↔ g | A.6.6. |
| `relay {outboxId, kind, payload}` → `relay-result` | m → g → m | Mail, VAT, LLM, invite-create; idempotent by `outboxId`, 7-day dedupe. |
| `reference {kind: 'din' \| 'fx-system', since, items[]}` | g → m | FR-20.87. |
| `update-offer {component, channel, version, supto, declared}` | g → m | The helper resolves and verifies it itself; undeclared SUPTO versions wait. |
| `home {orgId, epoch, state, fenceCutoff?}` | g → m | Freeze, unfreeze, fence, hold. |
| `master_outdated` | g → m | FR-20.58. |
| `clone-alarm {nodeId, addresses}` | g → m | FR-20.51. |
| `member-join {orgId, inviteId, iid, role}` | g → m | A.6.8. |
| `resend {orgId, coll, ids}` | g → m | A.6.4 collisions. |
| `desktop-repoint` | old home → its desktops (`/ws/desktop`) | FR-20.82: signed by the old home; `{server, caPem}`; the desktop keeps its id and key. |

#### A.6.8 Joining an on-prem org

1. **The admin creates the invite on the master.** The master asks global to create the global
   `Invite` row (`relay {kind:'invite-create'}`).
2. **The person accepts at lgrai.app** (`invite.controller.ts:17,48` → `account.service.ts:138`).
   Global sanctions `(iid, orgId)` but does **not** create the `User` (FR-20.5). It sends
   `member-join`, and the master creates the membership.
3. **If the master is offline,** the acceptance is recorded as pending and delivered on reconnect.
4. **The person sets their local credential** under their account. It is delivered by `cred-sync`.

#### A.6.9 The move state machine (on global, per org)

```mermaid
stateDiagram-v2
  [*] --> active_global
  active_global --> preflight: start (admin)
  preflight --> active_global: fail (POS open, import running, credentials missing, master unhealthy)
  preflight --> freezing: ok
  freezing --> copying: org_frozen + 2× home-cache TTL elapsed + enrollment codes/keys revoked
  copying --> verifying: bundle (no secrets, relative paths) + sealed credential verifiers
  copying --> active_global: abort (unfreeze)
  verifying --> active_global: digest mismatch (abort)
  verifying --> flipped: digests equal
  flipped --> repointing: epoch+1, home=master, homeEpochHighWater=epoch, mirror chain = master's seed head
  repointing --> active_master: GLOBAL sends desktop-repoint (desktops are connected to it), master unfrozen
  active_master --> [*]
```

- **Every transition** is an audit entry and a step in `org_moves.steps`, and every step is
  idempotent.
- **The reverse move** (`to_global`) waits for `watermark == head` **and** `mirror_blobs` complete,
  and **the master** sends the re-point.
- **`promote`** has no copy step. It requires `evidence` (FR-20.81), and it leaves global's legal
  series frozen after the flip until the site's last numbers are recorded.

### A.7 Sequence diagrams

#### A.7.1 A sale on the LAN, with a crash between save and print

```mermaid
sequenceDiagram
  participant T as Till (lgr-web)
  participant P as Shell proxy 127.0.0.1
  participant S as Supervisor (LAN ingress)
  participant A as Master API
  participant B as Bridge (Rust, till)
  participant F as ФУ (serial)
  T->>P: POST …/pos/session/S/transaction  Idempotency-Key: k1
  P->>S: same, pinned TLS + X-LGR-Desktop-Token
  S->>A: strip X-LGR-*, stamp source=lan, front secret
  A->>A: find POSTransaction{clientKey:k1}? none
  A->>A: generateUNP(device) — one counter per ФУ
  A->>A: save POSTransaction{clientKey:k1, requestHash, unpNumber, fiscal.state:pending}
  A->>B: fiscal:command (ISL frames) over /ws/fiscal-bridge
  B->>F: bytes
  F-->>B: answer (receipt n)
  B-->>A: fiscal:response
  A->>A: fiscal.state = printed, receiptNo = n
  A-->>T: 201 {transaction, receiptNo}
  Note over A: crash after the save, before the print?
  T->>A: retry with k1 (same body)
  A->>A: found, fiscal.state = pending
  A->>B: query the device's last receipt
  alt the device's last receipt carries this УНП
    A->>A: mark printed
  else
    A->>B: print once
  end
  A-->>T: 201 — never a second sale, УНП or receipt
```

#### A.7.2 The WAN drops and returns

```mermaid
sequenceDiagram
  participant S as Master supervisor
  participant A as Master API (tailer + journal)
  participant G as Global
  Note over S,G: connected — pages flow within seconds
  S-xG: WAN down (no frame for 75 s → socket dead)
  Note over A: tills keep selling, and the journal keeps one row per changed doc (bounded)
  Note over A: mail, VAT and LLM wait in the outbox (deterministic ids)
  Note over G: lgrai.app serves the org read-only, as of 14:01, and the org address shows a notice
  S->>G: reconnect (backoff + jitter) → hello {journalHead, chainHash}
  G-->>S: welcome {watermark, chainHash}
  loop until watermark == head (bulk paced against interactive RTT)
    S->>G: page (prevHash matches)
    G-->>S: ack
  end
  S->>G: relays (once each, by outboxId)
  Note over G: the notice clears, and the tunnel resumes
```

#### A.7.3 A remote edit through the tunnel

```mermaid
sequenceDiagram
  participant U as Owner's browser (at home)
  participant G as Global router
  participant S as Master supervisor (tunnel ingress)
  participant A as Master API
  U->>G: PUT https://regal-pz.lgrai.app/api/org/X/products/P
  G->>G: strip X-LGR-*, check that a credential is present, Host → org → home node → pod
  G->>S: req sid=17 (+ client ip, epoch)
  S->>A: stamp source=tunnel + front secret → front port
  A->>A: authorise with the master's session (__Host- cookie / bearer)
  A-->>S: 200
  S-->>G: res sid=17 200
  G-->>U: 200 (Set-Cookie Domain= stripped)
  Note over A,G: journaled and mirrored within seconds, and the tills see it at once
```

#### A.7.4 Cloud → master move

```mermaid
sequenceDiagram
  participant Ad as Admin (lgrai.app)
  participant G as Global
  participant S as Master
  participant D as Org's desktops (connected to global)
  Ad->>G: start move (regal-pz → node)
  G->>G: preflight: no POS session, fiscal command or import, master healthy, every person has a local credential
  G->>G: freeze (org_frozen), wait 2× the home-cache TTL, revoke enrollment codes and keys
  G->>S: bulk: export stream (relative paths, no password copies, no integrations, no FR-20 state)
  G->>S: sealed local-credential verifiers
  S->>S: import into the EMPTY org (its own path, not FR-13 Replace), create collections, seed the journal
  S-->>G: digests per collection + journal head + chain hash
  G->>G: compare → equal
  G->>G: epoch 3→4, home = node, homeEpochHighWater = 4, mirror chain = master's head
  G->>D: desktop-repoint {server, caPem} (signed by global)
  D->>S: same desktop id and key, tokens minted at the master, bridge restarts in place
  G->>S: home {epoch:4, state:active} → unfreeze on the master
  G-->>Ad: done + the Прил. 32 fields to file within 7 days
```

#### A.7.5 A restored (or snapshot-reverted) master

```mermaid
sequenceDiagram
  participant S as Master (went back in time)
  participant F as ФУ
  participant G as Global (mirror is newer)
  S->>S: boot: journal head < outside high-water mark → restore lock on every legal series
  S->>F: last receipt?
  F-->>S: receipt above the DB's → evidence confirmed
  S->>G: hello {journalHead: 1200, chainHash: X}
  G-->>S: nack chain_mismatch (watermark 1450, chain Y)
  Note over S: admin starts "recover from the mirror"
  S->>G: request the full org (re-seed, not a merge)
  G-->>S: every document + file as the mirror holds it (nothing on the mirror deleted)
  S->>S: replace the org's data, counters = max(mirror, device, person-read last numbers)
  S->>S: new instanceEpoch, reseed the journal, lift the lock
  S->>G: pages resume
```

An Air-gapped master has no mirror. It keeps the lock until a person enters the last issued numbers,
checked against the device's report, and resumes above them.

#### A.7.6 A lost master

```mermaid
sequenceDiagram
  participant Ad as Admin (lgrai.app)
  participant G as Global
  participant S as Old master (cut off, maybe still selling)
  Ad->>G: promote (attestation: master off or destroyed, tills disconnected, ≥ 24 h of silence)
  G-->>Ad: shows the loss window AND the duplicate-number risk, admin types the slug
  G->>G: epoch 4→5, home = global, fenceCutoff = watermark (14:01)
  G->>G: legal series FROZEN until the site's last numbers are recorded
  Ad->>G: records last invoice / receipt numbers from the site's paper and device report
  G->>G: series resume above them
  S->>G: hello {epoch:4}
  G-->>S: home_epoch_stale {fenceCutoff}
  S->>S: fence, export everything above fenceCutoff (sealed)
  Ad->>G: review → audited import (Прил. 42 model), a collision → credit note + re-issue
```

### A.8 Where every job runs

| Job (today's anchor) | On a master | On global, for an on-prem org | Notes |
|---|---|---|---|
| Fiscal status reset (`unified.ts:157-162`) | its orgs only | skipped | `status` is node-local. |
| Time sync (`unified.ts:165-171`) | yes, its printers | n/a | Pushes only a verified clock (FR-20.22). |
| Daily digest (`:177-184`) | yes, mail through the outbox | skipped | Deterministic outbox id; a day counts as done only after its mail is sent. |
| Backup (`:189-195`) | yes: local + off-site/vault | skipped (global's Layer-1 dump still covers the mirror) | FR-20.21; residency. |
| Retention (`:206-212`) | its orgs | skipped | `stripSettledCompareSummaries` gains an org filter (`retention.service.ts:97-104`). |
| Desktop reaper (`:220-227`) | its desktops | skipped | |
| Migrations (`packages/migrations`) | its orgs | only orgs whose home is global | FR-20.5. |
| Mongo TTL indexes | `mongod` | `mongod` | |
| Files analyze/commit, manual backups (`background/task.service.ts`) | yes | refused (writes) | Stale `processing` rows are failed by owner heartbeat. |
| Archive (manual, `file.controller.ts:442-492`) | yes | refused | |
| **New:** tailer, page builder, high-water mark, restore lock | yes | — | P3 / P1. |
| **New:** mirror applier, tunnel router, IdP, relays, move orchestrator, `cred-sync` | — | yes | P2–P3. |
| **New:** outbox worker, identity-feed apply, licence check | yes | — | P2. |
| **New:** reconcile | both | both | One-way; the home wins (FR-20.70). |
| **New:** update helper | supervisor | — | P1. |

### A.9 Trust boundaries and secrets

| Boundary | Authenticated by | Secret lives |
|---|---|---|
| Browser ↔ global | user JWT (global `JWT_SECRET`): the tab's bearer token; `__Host-` cookies, ignored on same-site requests (P0a-8) | `lgr-secret` |
| Browser ↔ master (tunnel, `<slug>.lgrai.app`) | master session (master `JWT_SECRET`, `__Host-` host-only cookie), via the IdP; global checks only that a credential is present (FR-20.78) | master `keys/` |
| Desktop ↔ supervisor (LAN) | pinned master CA (key held by the supervisor) + desktop token (master `DESKTOP_TOKEN_SECRET`) + the user's master session | master `keys/`; the desktop's key in its keystore |
| Supervisor ↔ API | front secret (per boot) on the front port; the control socket's OS permissions | memory; socket ACL |
| Master ↔ global (uplink) | node assertion (Ed25519) → node token (`NODE_TOKEN_SECRET`); OS-store TLS | node key in master `keys/`; `NODE_TOKEN_SECRET` in `lgr-secret` |
| Global → master assertions | `IDP_SIGNING_KEY`, `LICENCE_SIGNING_KEY` (Ed25519) | `lgr-secret`; public halves **built into the package** |
| Global → master credentials | sealed to the node key | `onprem_credentials` (global), `local_credentials` (master) |
| API ↔ `mongod` (master) | SCRAM + keyfile, on loopback | master `keys/` |
| **Never on a master** | SendGrid, Stripe, OAuth client secrets, Claude/Anthropic, Drive client, `DESKTOP_RELEASE_GITHUB_TOKEN`, global `JWT_SECRET`/`DESKTOP_TOKEN_SECRET`, the seal private key (D-12) | — |

### A.10 Failure modes

| What fails | What the shop sees | What a remote user sees | Recovery |
|---|---|---|---|
| Internet line | nothing | read-only at lgrai.app, "as of …" | automatic catch-up |
| Master PC off or crashed | tills: "server not answering — retrying"; кочан if it lasts | read-only at lgrai.app | service restart; standby master (P4) |
| `mongod` or API crash | the same, for seconds | the same | supervisor restarts it; idempotent retries |
| A till's LAN cable | that till retries; no double sale | — | reconnect |
| Master address changed (DHCP) | a short blip | — | desktops find it by nodeId (FR-20.28) |
| A global pod restart | nothing | in-flight requests fail, then reconnect | the uplink reconnects |
| Master revoked on global | a banner; **sales continue** | read-only mirror | re-register, or a move |
| Master fenced (another node became home) | **tills stop writing for that org**, banner says why | the org is writable wherever its new home is | export + audited import (FR-20.84) |
| A bad release on the master | — | — | crash-loop → pointer back to `last_known_good`, offline |
| Power loss during an update | — | — | the helper finds the pointer and versions on disk; switches back if the new version is not healthy |
| Master restored from a backup / snapshot reverted, WAN down | legal issuing **locked** until evidence is entered | — | re-seed from the mirror when linked; person + device evidence when not |
| A cloned master | both lock their legal series, alarm | — | sys-admin picks the real one; the other is re-installed |
| Master clock jumped (CMOS reset) | the time sync refuses to push; a banner | — | a person confirms after the clock is corrected |
| Master disk full | alarm at 10 %; writes fail before data does | — | free space; backups elsewhere |
| Tailer history lost | nothing at the shop | mirror paused | journal epoch bump → reconcile → resume |
| Master disk dies | tills stop | read-only at lgrai.app | **replace**: promote + move to the new PC (FR-20.81); desktops re-pair |
| Master stolen | tills stop | read-only | promote; revoke the node |
| Global down | nothing | lgrai.app down | — (relays queue) |
| Global restored from an old dump | nothing | the org is in `hold` (read-only) | its node reconnects or a sys-admin releases it |
| Mirror page refused (isolation, chain) | nothing | mirror lags | alarm; a person inspects |
| A desktop missed a CA rotation or a re-point | that desktop cannot connect; a clear message | — | one-action re-register |

---

## Part B — Implementation

### B.0 How to read the steps

- **What each step lists:**

  | Field | Meaning |
  |---|---|
  | Touches | existing code, with anchors |
  | Adds | new files |
  | Tests | what proves it |
  | AC | FR-20 §10 numbers |
  | Size | S ≤ 2 days · M ≤ 1 week · L = 1–3 weeks, for one developer |

- **Kill switches** for every step are in the B.10 table.
- **Step ids** look like `P0a-1` and `P1-6`.
- 🏗 marks a step that touches production infrastructure.
- **Every step is one PR** off `origin/master`, in a worktree. It runs `bun run test` and `bun run
  build`, plus `bun run test:e2e` where the UI changes, and passes CI's Linux gate (self-hosted on
  mars since #126).

### B.1 P0a — Fixes and hardening the rest depends on

**P0a-1 — Every by-id route scoped by org** (FR-20.7) · M
- **Touches** every route that reads, updates or deletes a document by id. The step generates the
  inventory from the route table.
- **Adds:**
  - `findByIdInOrg`, `updateInOrg` and `deleteInOrg` on the DAL base repository;
  - a body schema on every PUT, rejecting `orgId` (with CLAUDE.md's open item on missing body
    schemas);
  - `orgId:null` exchange rates read-only through org routes.
- **Tests:** `tenant-isolation.flow.test.ts` gains a by-id probe over the real route table (a
  document in org A, called as org B → 404); the same in the e2e `security` project.
- **AC 5.** Must land before P3-2.

**P0a-2 — PDF rendering that opens no socket** (FR-20.25) · M
- **Touches:** `reporting/src/pdf/base.pdf.ts`.
  - markdown → HTML with `marked`;
  - `puppeteer.launch({executablePath: config.pdf.chromePath, pipe: true})`;
  - `page.setContent(html)`, then `page.pdf()`;
  - `--no-sandbox` only as root.
- **Tests:**
  - the 68 export tests and the FR-06 PDF tests pass unmodified;
  - a unit test asserts no new listening socket during a render (hook `net.Server.prototype.listen`
    and check the OS socket table).
- **AC 10.**

**P0a-3 — `/ws/tasks` authenticates in its first message** (FR-20.78) · S · [#154](https://github.com/gjovanov/lgr/issues/154)
- **Touches:** `portal-api/src/websocket/ws.server.ts:31-69` and the `useWebSocket` client.
- **The pattern:** the same first-message-within-10-s structure as `/ws/desktop`
  (`websocket/desktop.ts:66-112`), but carrying the user's bearer token. `/ws/desktop` carries a
  desktop token.
- **AC 11.**

**P0a-4 — Idempotent hot path, crash-safe** (FR-20.37) · M · [#155](https://github.com/gjovanov/lgr/issues/155)
- **Adds:**
  - `clientKey` and `requestHash` on `POSSession`, `POSTransaction`, `Invoice` and
    `Invoice.payments[]`, with a unique `{orgId, clientKey}` per collection;
  - `POSTransaction.fiscal{state, receiptNo, printedAt}`;
  - a `services/biz/hot-path-key.ts` helper: find by key → compare hash → return, resume or 422.
- **Touches:** `pos.controller.ts:303,409,568,825`; the cash-sale create, invoice `/send` and
  payment-record routes; `pos-ui` and the invoicing forms (one key per attempt, reused on a retry).
- **The resume rule:** on `fiscal.state=pending`, ask the device for its last receipt before
  printing. The Eltrade and Tremol drivers expose it, and the Eltrade driver already voids an
  interrupted open receipt.
- **Tests:**
  - 5 concurrent same-key requests → one document, one movement, one fiscal command, on the Eltrade
    simulator (`tests/helpers/eltrade-simulator.ts`);
  - a kill between the save and the print, then a retry → one receipt;
  - same key, different body → 422.
- **AC 7, 18, 57.**

**P0a-5 — One УНП counter per fiscal device, rollback-safe** (FR-20.45) · S · [#156](https://github.com/gjovanov/lgr/issues/156)
- **Lands after P0b-7** (its runner) and P0b-6 (its guard): the device is not fiscalised yet, so the
  order costs nothing.
- **Touches:** `services/biz/sequence.service.ts:67-92`. The key becomes `UNP-<device>`.
- **Adds:** migration `0002-unp-per-device`. Per device, the counter becomes the maximum of every
  `UNP-<device>-*` counter and of the highest `unpNumber` suffix (`pos.controller.ts:619`).
- **Rollback safety, for one release:** each allocation also `$max`es the old per-operator counters
  to the device maximum, so a rolled-back binary still cannot re-issue a number.
- **Tests:** two operators → consecutive suffixes; the first number after the migration is above
  every issued one; a rollback simulation (the old allocator after the new) → no repeat.
- **AC 12.** ⚠ This is a SUPTO-relevant change: `docs/supto/DATABASE-SCHEMA.md` and
  `FUNCTIONAL-DESCRIPTION.md` §2 are corrected in the same PR.

**P0a-6 — Schedulers independent; tasks owned** (FR-20.23) · S
- **Touches:** `unified.ts:153-229` becomes a `schedulers` registry, each scheduler with its own
  `try/catch` and a health record.
- **Adds:** `BackgroundTask.owner{process, pod, heartbeatAt}`. At boot, only tasks whose owner's
  heartbeat is stale are failed.
- **AC 6** (in part).

**P0a-7 — Timeouts on every outbound call** (FR-20.53) · S
- **Touches:**
  - `email.service.ts:117-138`;
  - `company-lookup.service.ts:47,164`;
  - `oauth.service.ts:316-339`;
  - `backup-destinations.service.ts`;
  - `s3-client.ts:180`;
  - `release-download.ts:169-181` (the redirect hop).
- **Each call** gets an `AbortSignal.timeout`.
- **Tests:** a black-holed address fails within the timeout.

**P0a-8 — lgrai.app made safe to have subdomains** (FR-20.72, D-13) · M
- **Why:** org addresses (`regal-pz.lgrai.app`) are same-site with lgrai.app. A master's
  JavaScript could otherwise plant cookies lgrai.app reads, and a master's pages could make
  same-site requests that carry the person's lgrai.app cookie.
- **Touches:**
  - `portal-api/src/auth/session-cookie.ts` (`auth`), `auth/handoff-cookie.ts` (`oauth_handoff`,
    `oauth_pending`) and `controllers/oauth.controller.ts:49-51` (`oauth_state`) take `__Host-`
    names, `Path=/` and `Secure` always (browsers treat `http://localhost` as secure, so dev keeps
    working);
  - `services/biz/session-token.ts`, the rules all eight auth plugins share, ignores a cookie on a
    request whose `Sec-Fetch-Site` is `same-site`. A browser that sends no fetch metadata falls back
    to an `Origin` check on writes;
  - response headers: `Cross-Origin-Resource-Policy: same-origin` and `Origin-Agent-Cluster: ?1`.
    The CORS allow-list never matches a subdomain.
- **Two releases:** release N writes both names and reads either. Release N+1 reads only the
  `__Host-` names. Both ship before P3-4, while no subdomain serves anything. Nobody is signed out:
  the SPAs authenticate with the tab's bearer token, and only a cookie-only request (a plain
  download link) needs a fresh sign-in after the switch.
- **Tests:**
  - a planted plain `auth` cookie is ignored;
  - a same-site request carrying the session cookie answers 401;
  - the OAuth callback, a cross-site navigation, still signs in;
  - the suites that read cookie names (`oauth-pending-registration.flow.test.ts`,
    `auth-precedence.flow.test.ts`) move to the new names.
- **AC 39.** Must land before P3-4. It is off the critical path.

### B.2 P0b — Foundations (no behaviour change on global)

**P0b-1 — Node role and config** (FR-20.1, FR-20.17) · S · [#157](https://github.com/gjovanov/lgr/issues/157)
- **Touches:** `packages/config/src/index.ts`.
  - `node: {role, id?}` and `pdf: {chromePath}`.
  - Cloud-only secrets are optional when `role=master`.
  - `requiredSecret` (`:126-151`) also refuses the values in `.env.example` and the compose files.

**P0b-2 — Home registry, gate by effect, and the Mongoose write guard** (FR-20.3, FR-20.4) · L
- **Adds:**
  - `db/models/org-home.model.ts` and `Org.homeEpochHighWater`;
  - `packages/node/src/home/home.service.ts`: `homeOf` with a 5 s cache and change-stream
    invalidation on global; `isHomeHere`; `hold` when the two records disagree;
  - `home-guard.ts`, import-pure;
  - a route marker (`readOnly`), declared on every route; reports and POST exports are `readOnly`;
  - a **Mongoose plugin**: on any save, update, insert or delete of an org-scoped model, it refuses
    when `!isHomeHere(orgId)`, and refuses any write inside a read-only request context
    (`AsyncLocalStorage`);
  - an **explicit list** of the application's raw and bulk write sites, each guarded, plus a test
    that fails on any new site;
  - legal allocations (`sequence.service.ts`, `invoice-numbering.service.ts`) read the home record
    inside their transaction.
- **Touches:** registered beside `isForeignOrg` at `portal-api/src/auth/auth.service.ts:83` and
  `app-auth.service.ts:80` in seven packages.
- **Tests:** `home-gate.flow.test.ts` walks the route table:
  - every route is classified;
  - every writing route → 409 for a foreign-home org;
  - `readOnly` routes write nothing (the context makes them throw);
  - a service-level write to a mirrored org is refused by the plugin.
- **AC 1, 2, 56.**

**P0b-3 — Cross-org writers, sweeps and migrations** (FR-20.5) · M
- **Touches:**
  - `identity/account.service.ts:35-46,127-128` and `identity.service.ts:290-336` skip
    foreign-home memberships;
  - org creation (`services/src/biz/auth.service.ts:193-198`; `account.service.ts:169`;
    `oauth.service.ts:655`) and invite accept (`account.service.ts:138`) refuse foreign-home orgs;
  - desktop enrollment refuses foreign-home orgs;
  - `unified.ts:157-162` is filtered by home;
  - `retention.service.ts:97-104` gains an org filter;
  - the migrations runner is filtered by home.
- **AC 3.**

**P0b-4 — Reads that write** (FR-20.6) · S
- **Touches:**
  - `invoice-export.controller.ts:363-377` (`ensureCompanionNumber`) asserts the home and checks it
    inside its claim;
  - `app-hub.service.ts:24-37` skips the lazy insert off-home.
- **Adds:** a committed list of GET-reachable writers, with a test.
- **AC 4.**

**P0b-5 — Schedulers gated by home** (FR-20.85) · S
- **Touches:** the org loops of the digest (`digest-runner.service.ts:185-218`), backup
  (`backup-runner.service.ts:557-608`) and reaper (`desktop.service.ts:575-588`). Retention is
  covered in P0b-3.
- **AC 6.**

**P0b-6 — Scripts refuse to write elsewhere** (FR-20.4) · S
- **Adds:** `scripts/lib/home-guard.ts`, plus a scan test over `scripts/*.ts`.
- **Touches:** every writing script, and `scripts/backfill-movement-reference.ts:46-131`, which reads
  the non-existent `organizations` collection: fix it, and require `--org`.

**P0b-7 — Versioned migrations run themselves** (FR-20.19) · M
- **Adds:**
  - `packages/migrations/src/runner.ts`: discover, lock, run in order, record, and refuse a changed
    checksum;
  - `0000-baseline`;
  - `lgr-api migrate`;
  - filtering by home.
- **Touches:** `unified.ts`, which migrates before `listen` when `MIGRATIONS_AUTO=true`. That is the
  default on masters; global switches it on after one release of the CLI in `deploy-prod.sh`.
- **Tests:** every migration runs twice on a seeded database.
- **AC 8.**

**P0b-8 — Relative file paths, expand then contract** (FR-20.24) · M
- **Release N** ships `services/biz/files/stored-path.ts`:
  - `toStored(abs) → rel`;
  - `resolveStored(rel | legacyAbs)`;
  - validation: no `..`, no absolute path, no drive letter.

  Every reader uses it, and `File.sha256` is added and backfilled.
- **Release N+1** switches the writers and runs `0001-relative-file-paths`. The writers are:
  - `doc-store.service.ts:28,155,187,193,216`;
  - `file.service.ts:16-23,57`;
  - `archive.service.ts:51-57,229,345`;
  - `backup-restore.service.ts:502-506,706`;
  - `doc-import.controller.ts:90-97`;
  - `bill-import.controller.ts:41-48`.
- **AC 9.**

**P0b-9 — A reproducible, allow-listed server build** (FR-20.25, FR-20.26) · M
- **Touches:**
  - `.gitignore:7` (commit `bun.lock`; CI uses `--frozen-lockfile`);
  - `.dockerignore` (S-10);
  - the `Dockerfile` runtime stage, built from the allow-list.
- **Adds:**
  - `build:server`: `bun build … --target=bun` with mongodb's optional native modules as externals.
    The bundle carries the 8 UI `dist/` folders, fonts, the vetted-script allow-list and its scripts,
    and `server-manifest.json`;
  - `scripts/check-package.ts`, which fails on any of: gitignored paths, `.secrets/`, `*.seal.key`,
    `.env*`, `lgr-secret` key names, a third-party script origin in a built UI, or any allow-listed
    script that writes `Invoice`, `POSTransaction` or `CashOrder`.
- **Spike:** `bun build --compile --target=bun-<os>-<arch>-baseline`. Adopt it if it boots and
  renders a PDF.
- **AC 21, 66, 67.**

**P0b-10 — Bundles exclude FR-20 state** (FR-20.3) · S
- **Touches:** `backup-bundle.service.ts:62-79`. `tenantCollections()` excludes the metadata's
  node-state list.
- **Tests:** a bundle of a seeded org contains none of them; every model with an `orgId` is
  classified.
- **AC 55** (in part).

**P0b-11 — Docs** · S
- `CLAUDE.md`: 70 models.
- `docs/architecture/desktop.md` and `overview.md`: made current.
- `docs/architecture/nodes.md`: Part A of this plan.
- `docs/supto/` corrections, as listed in FR §2.8.

### B.3 P1 — The master, on its own (Air-gapped)

**P1-1 — Supervisor skeleton** (`packages/server`, Rust) · L
- **Adds:** subcommands `service install|uninstall|run`, `status --json`, `diagnostics`,
  `backup now`, `run-script <allow-listed name>`, `setup-token`, `update-helper`.
- **Windows:** `windows-service`. Recovery 5/30/60 s with a 24 h reset (roomler
  `win_service/mod.rs:234-268`). The service runs as `NT SERVICE\LGRServer`; `LGRServerUpdate`
  (LocalSystem) runs the helper.
- **Linux and macOS:**
  - `lgr-server.service` (`User=lgr`, `Restart=always`, `RestartPreventExitStatus=7 8`);
  - `lgr-server-update.{service,path}` (root, woken by a wake file whose content is ignored);
  - LaunchDaemons on macOS.
- **Children** run in a Job Object or process group, with backoff from 2 s to 60 s.
- **IPC:** NDJSON over a pipe or socket, with a pool of 4 listening instances (roomler
  `crates/localapi`).
- **Tests:** Rust unit tests; a CI job installs the service on Windows and Linux, kills children,
  and asserts the restarts and the exit codes.

**P1-2 — `mongod` under the supervisor, and the machine check** (FR-20.13, FR-20.15) · L
- **Adds:**
  - checksum-pinned MongoDB 7.0 binaries per OS and arch (`mongod.lock`);
  - **first boot:** keyfile → `mongod --replSet rs0 --bind_ip 127.0.0.1 --port <chosen> --auth
    --keyFile` → `rs.initiate` → the SCRAM user;
  - the WiredTiger cache capped (0.5 GB by default below 8 GB of RAM, the 2026-10-08 OOM lesson);
  - the oplog sized for at least 30 days of the hosted orgs' writes (FR-20.15): 2 GB to start,
    with the window it actually holds shown on the status page and raised before it drops under
    30 days;
  - **explicit creation of every replicated collection** with `changeStreamPreAndPostImages`, from
    the metadata;
  - **preflight**, in the MSI custom action and in `lgr-server preflight`: AVX by CPUID or
    `/proc/cpuinfo` or `sysctl`; ARMv8.2; RAM; disk; path type; VC++;
  - the FCV routine for major upgrades.
- **Tests:** a CI matrix boot; vmtest `no-avx` on Linux and on Windows.
- **AC 14.**

**P1-3 — The supervisor's ingresses, and the API behind them** (FR-20.16, FR-20.18, FR-20.23) · L
- **Supervisor:**
  - **the LAN ingress:** rustls on the master's certificate, held by the supervisor, on port 4443;
    the source stamp; WebSocket upgrade passthrough;
  - **the console ingress** on loopback, during setup only, opened with the one-time setup token;
  - **header stripping;**
  - **the egress proxy:** CONNECT on loopback, with the machine proxy, PAC and authentication, and
    the OS roots exported to `NODE_EXTRA_CA_CERTS`.
- **API:**
  - one HTTP listener on `127.0.0.1:<front port>` (`unified.ts:109`), requiring the front secret and
    a `Host` on its allow-list;
  - a control socket for `status`, `stop` and `page`;
  - `source` read from the stamp, never from the client;
  - `/internal/*` and `/api/setup/*` refused on HTTP;
  - the desktop-token gate for `source=lan`;
  - Swagger off; register and orgs off outside setup.
- **Tests:**
  - LAN without a token → 401;
  - a forged `X-LGR-*` never reaches the API;
  - `/internal/*` → 404 through the LAN and the tunnel;
  - the WebSocket endpoints work through the LAN ingress;
  - setup without the token → refused.
- **AC 15, 47, 48.**

**P1-4 — Certificates and the outside high-water mark** (FR-20.30, FR-20.51) · M
- **Adds**, in the supervisor:
  - the CA and leaf certificate (`rcgen`), with SAN refresh on an address change;
  - the CA's SPKI fingerprint exposed over IPC and DNS-SD;
  - rotation announced a week ahead;
  - `keys/journal-hw`: the last journal seq and chain hash per org, written after each page is
    built, outside the database;
  - the boot comparison with the database's head → the restore lock.

**P1-5 — People on a master** (FR-20.40, FR-20.41, FR-20.42) · M
- **Adds:**
  - `local_credentials` and a local sign-in route (LAN and console only, with backoff);
  - for an Air-gapped master, full local `Identity` handling (FR-19's model);
  - for a linked master, refusal of person edits (`applyAdminIdentityEdit`, `identity.service.ts:
    288-336`), pointing to lgrai.app;
  - a PIN pad in `pos-ui` (×4 locales).
- **Tests:** no lockout (backoff); a tunnel request for local sign-in → 404; Air-gapped people
  management.
- **AC 64, 65** (Air-gapped part).

**P1-6 — Desktop: discovery, pairing, pinned trust, proxy** (FR-20.28–20.36) · L
- **Adds:**
  - `src/discovery.rs`: `DnsServiceBrowse` on Windows, `mdns-sd` elsewhere; finding a master by
    nodeId;
  - `src/trust.rs`: the one client;
  - `src/proxy.rs`: `hyper` on a stable port, the boot secret, Host and Origin checks, WebSocket
    upgrades, storage cleared on re-point.
- **Touches:**
  - `src/enroll.rs:3-7,36-42` (`trust.rs`, `caPem`, `fp`, six words);
  - **`src/presence.rs:115`** and **`src/install.rs:371,391-397`**, which move onto `trust.rs`: the
    updater fetches the manifest and the bytes through it, and its two signature checks are
    unchanged;
  - `src/validate.rs:97-127` and `desktop-ui/src/server-url.ts:22-60` (one rule, with a shared table
    test);
  - `src/settings.rs:32-33,42`;
  - `src/bridge.rs:271-305,476`;
  - `src/main.rs:523-545` (restart in place);
  - the onboarding and unreachable pages.
- **Tests:** pin mismatch refused; Host check; missing secret; the CDP walk against a local master;
  a forged server refused.
- **AC 16.**

**P1-7 — Packaging and release** (FR-20.10, FR-20.12) · L
- **Adds:**
  - **the MSI** (`packages/server/wix/main.wxs`): per-machine; a deferred non-impersonated custom
    action creates the service and never starts it inside the action;
  - **versioned directories:** `versions/<v>/` plus a `current` pointer. The MSI installs the first
    version and the helper adds the rest;
  - **the firewall rule** on the Domain, Private and Public profiles, `RemoteAddress=LocalSubnet`;
  - **Linux packages:** `.deb`, `.rpm` and a tarball, with maintainer scripts that reload but never
    start or stop;
  - **the Compose bundle**, which replaces the dead `start:unified` (`docker-compose.yml:39`);
  - **`server-release.yml`:** roomler's `sign-windows@<sha>`, GPG `.asc`, SLSA, a hard fail when
    unsigned, and the `supto` and `declared` release fields;
  - **`installer-smoke`;**
  - **the SSPL source offer.**
- **AC 13, 21.**

**P1-8 — The server updater** (FR-20.20) · L
- **Adds** to the helper:
  - it resolves the manifest itself (lgrai.app's public signed manifest, or a local file when
    Air-gapped);
  - it downloads into a SYSTEM/root-owned staging directory;
  - two signatures, and the version read from inside the bytes;
  - it installs into `versions/<v>/`, switches `current` and restarts the service;
  - it confirms the service is up, and switches back if not;
  - it keeps two versions.
- **Supervisor:**
  - the window and the deferrals, read from the control socket's `posOpen` and `fiscalInFlight`;
  - an alarm after 7 blocked windows;
  - deferral after network transitions;
  - `last_known_good` after 5 minutes;
  - a crash loop switches the pointer back, offline.
- **AC 19, 59.**

**P1-9 — Backups on the master** (FR-20.21) · M
- **Touches:** `backup-runner.service.ts` and `backup-destinations.service.ts`. The changes:
  - a `local-path` destination;
  - S3 with the region checked;
  - Drive only with an attested EU data region;
  - the vault sealed with the org's own key pair;
  - pushes go through the egress proxy.
- **Adds:** an uploads tarball and restore-verify.
- **AC 20, 62.**

**P1-10 — Time and the fiscal clock** (FR-20.22, FR-20.49) · S
- **Touches:** `time-sync.service.ts:23,82-85`. The check reports *unknown* rather than 0. The OS
  clock is pushed only if it was verified within 24 h and the step is ≤ 2 min; otherwise a person
  confirms.
- **Adds:** the 2-hour device rule per workstation, which reads `lastCommunicationAt`.
- **AC 58.**

**P1-11 — P1 field lanes** · M
- Part F's T-3 against the P1 build: `shop-standalone` (`msi` on Windows 11 and 10, `deb`,
  `compose`, `k8s`), `no-avx` and `soak`.
- The lab rig with the real Eltrade A3.
- **AC 13–21, 47–50, 57–59, 64–67** (the master side).

### B.4 P2 — The cloud link

**P2-1 — Node registry on global** (FR-20.2) · M 🏗
- **Adds:**
  - the models (A.5.1), with ephemeral keys reaped after 24 h;
  - `/api/org/:orgId/nodes/*` and `/api/node/v1/{enroll,token}` behind a deny-by-default
    `NodeAuth`;
  - `/settings/servers`;
  - `NODE_TOKEN_SECRET`, sealed.

**P2-2 — The uplink** (FR-20.52, FR-20.53) · L 🏗
- **Global:**
  - `packages/node/src/uplink/server.ts`, mounted beside the existing WebSockets (`unified.ts:74-76`);
  - first-frame authentication;
  - `node_presence` with a heartbeat;
  - **a second connection from the same nodeId → `clone-alarm`**;
  - ingress timeouts in `lgr-deploy`.
- **Supervisor:** both sockets; the machine proxy, PAC and authentication; the OS trust store;
  backoff; liveness; pacing.
- **Tests:** a two-process harness behind a TLS/WSS front; the chaos proxy; the `corp-proxy` lane.
- **AC 22, 50** (global side).

**P2-3 — Control channel, licence, health, version skew** (FR-20.55, FR-20.57, FR-20.58) · M 🏗
- **Adds:**
  - the control handlers (A.6.7);
  - `LICENCE_SIGNING_KEY` (sealed), its public half built into the package;
  - `master_outdated` as a control message;
  - `/admin/nodes`;
  - revocation semantics: 4403 stops the uplink only.
- **AC 26, 53, 60, 61.**

**P2-4 — "Sign in with LGR", and on-prem credentials** (FR-20.39, FR-20.40) · L 🏗
- **Global:**
  - `/idp/authorize`, `idp_codes` and `idp-redeem`;
  - `IDP_SIGNING_KEY` (sealed), its public half in the package;
  - *Account → On-prem servers*: set a local password or PIN; equality with the global password is
    refused; `onprem_credentials`; `cred-sync`.
- **Master:** `/auth/idp/redeem`; the login button; `__Host-` session cookies on node hosts.
- **Desktop:** `lgr://login` for a master.
- **AC 24, 65.**

**P2-5 — Identity feed** (FR-20.43, FR-20.44) · M
- **Adds:** `identity.changed` events from every Identity writer → per-node batches → a daily full
  reconcile.
- **The master** applies them and ends sessions.
- **Tests:** a payload scan for `$argon2`, `$2a$`, `$2b$`, `$2y$` and token shapes; revocation
  within 60 s.
- **AC 23, 25.**

**P2-6 — Relays and the outbox** (FR-20.59, FR-20.86) · M
- **Master:** `outbox` with deterministic ids. `email.service.ts`, the company lookup, LLM steps and
  off-site pushes are enqueued. The digest completes only after its send.
- **Global:** relay handlers for mail, VAT, LLM and invite-create; a 7-day dedupe; the reference
  feeds.
- **AC 27.**

**P2-7 — Desktop updates through the master** (FR-20.56) · M
- **Master:** fetches desktop releases through lgrai.app's download endpoint
  (`release-download.ts:226-261`) and answers `/api/desktop/v1/update` from its cache.
- **Desktop:** already handled by P1-6's `trust.rs` change to the updater.
- **AC 28.**

**P2-8 — P2 field lanes** · M
- Part F's T-4 (`shop-linked` at Control) and T-5 (`shop-corp`, on Windows Server 2022 and 2019).
- **AC 22–28, 53, 60, 61, 65.**

### B.5 P3 — Mirror, remote access, moves

**P3-1 — Capture: tailer, journal, history loss** (FR-20.61, FR-20.62) · L
- **Adds** `packages/node/src/replication/{tailer,journal,seed,engine}.ts`, from FR-16.18–16.23:
  - pre- and post-images on explicitly created collections;
  - batches cut at transaction boundaries;
  - one transaction per batch;
  - the lease;
  - **history loss → `journalEpoch` + 1 and a full re-journal by upsert**;
  - indexes on `{coll, docId}`;
  - the replication metadata (A.5.3) on all 70 models.
- **AC 29.**

**P3-2 — Pages, the hash chain, and the mirror apply** (FR-20.63–20.68) · L
- **Master:**
  - pages over the control socket (BSON, zstd), projected to home-owned fields;
  - the chain hash;
  - the supervisor's bulk transport with pacing.
- **Global:** `packages/node/src/mirror/apply.ts`:
  - one transaction;
  - `Org` by `{_id}`;
  - R by `{_id, orgId}`;
  - S by `$set` of home-owned fields;
  - tombstones;
  - collision → delete + insert + `resend`;
  - `identityId` only where sanctioned;
  - a `prevHash` check;
  - the watermark and chain last;
  - isolation checks;
  - dead letters and alarms.
- **Tests:**
  - chaos, then digest equality;
  - forged pages refused;
  - the Stripe webhook survives;
  - `FiscalDevice.status` never crosses;
  - an unsanctioned membership is applied inert.
- **AC 30–33.** **Requires P0a-1.**

**P3-3 — Files** (FR-20.69) · M
- **Adds:** the per-org blob lane; storage by `(org, sha256)`; `mirror_blobs`; global reads mirrored
  files by content; the metadata-only option.
- **AC 52, 63.**

**P3-4 — The tunnel and org addresses** (FR-20.72–20.74, FR-20.78) · L 🏗
- **Requires P0a-8,** in both of its releases.
- **`lgr-deploy`:**
  - a `*.lgrai.app` wildcard DNS record at Cloudflare. Names that have records of their own, such
    as the mail-authentication ones, are unaffected;
  - a cert-manager DNS-01 issuer and a `*.lgrai.app` wildcard certificate;
  - an ingress host rule for `*.lgrai.app`.
- **Global:**
  - `org_addresses`: a request from the org's admin, approval on the sys-admin Nodes page, the
    reserved-label list, a check that the label has no DNS record of its own, the 63-character
    limit, and retirement (a notice for 12 months, never reissued);
  - the router: Host → org → home node → pod, with pod-to-pod forwarding;
  - the edge filter for anonymous requests, with rate limits;
  - framing, flow control, and header and cookie handling.
- **Supervisor:** the tunnel ingress, with WebSocket passthrough.
- **AC 34, 39.**

**P3-5 — Read-only mode on lgrai.app** (FR-20.75) · M
- **Global:**
  - the org at lgrai.app serves the mirror under global's own session, with `readOnly` routes only;
  - `GET /api/org/:orgId/home` returns `{home, online, asOf}`;
  - a banner in `ui-shell`;
  - the node address serves **only a static notice** while the uplink is down;
  - no global token or cookie on node hosts.
- **AC 34, 39.**

**P3-6 — Moves, promotion, replacement** (FR-20.79–20.84) · L
- **Global:**
  - the `org_moves` state machine (A.6.9);
  - the freeze, with 2× cache TTL and enrollment revocation;
  - an exporter that reuses `backup-bundle.service.ts`'s streams, minus node state, integrations and
    password copies;
  - sealed credential verifiers;
  - re-point from global (to a master);
  - **promotion with evidence, a series freeze and recording of the site's last numbers**.
- **Master:**
  - the importer for an empty org;
  - collection creation; journal seeding; digests;
  - re-point to lgrai.app (back to the cloud);
  - the fence with `fenceCutoff`;
  - the export above the cutoff;
  - the audited import (the Прил. 42 model; collision → credit note + re-issue).
- **Portal UI:** the move, promotion and replacement wizards.
- **AC 35, 37, 51, 54.**

**P3-7 — Restore lock, clones, re-seed** (FR-20.51, FR-20.71) · M
- **Adds:**
  - the restore lock driven by the high-water mark, the device's last receipt, the chain mismatch,
    and person-entered numbers;
  - FR-13's in-app restore routed through the supervisor for home orgs;
  - clone detection on the LAN (DNS-SD `bootNonce`) and by global (`clone-alarm`);
  - **re-seed from the mirror**, which replaces the org's data, then counters above the evidence;
  - a one-way digest reconcile that never deletes or alters issued sales.
- **AC 36, 49, 50.**

**P3-8 — Observability, SUPTO hand-off, home hold** (FR-20.3, FR-20.50, FR-20.98–20.101) · M
- **Adds:**
  - the status page, the nodes page, digest lines and alarms;
  - the Прил. 32 panel;
  - the `supto` and `declared` release fields enforced for masters **and for global's deploys**
    (the `deploy-prod.sh` gate);
  - the remote-inspection path recorded for off-site masters;
  - the `hold` state and the global disaster-recovery runbook step.
- **AC 40, 55.**

**P3-9 — P3 field lanes and regal** · M
- Part F's T-6 (Full), T-7 (jupiter: `two-shops`, `restore-and-lost`) and T-8 (anchor and
  `shop-prod`).
- Then T-9's release gate.
- Then Part C.4.
- **AC 29–46, 49–56, 63.**

### B.6 P4 — Options (sketch only; each needs a decision on field evidence)

- **Standby master** (FR-20.102) · L
  - A second PC as a secondary, plus an arbiter.
  - The `mongod` LAN exposure is limited to the other member (TLS + keyfile).
  - One node identity; only the primary runs the API and the uplink.
- **Offline till** (FR-20.104) · L+
  - It needs an FR amendment first, and НАП's answer (Q8).
  - Receipts only: the drivers run in the desktop, the till owns the УНП for its own device, and its
    outbox is imported as already-fiscalised sales.
- **TLS passthrough** (FR-20.77) · M
- **Air-gapped → linked** (FR-20.83) · M

### B.7 Order, lanes and the critical path

| Lane | P0 | P1 | P2 | P3 |
|---|---|---|---|---|
| **A — server (TS)** | P0a-1…7, P0b-1…11 | P1-3 (API), P1-5, P1-9, P1-10 | P2-1, P2-3…P2-7 | P3-1, P3-2 (TS), P3-3, P3-5…P3-8 |
| **B — supervisor + packaging (Rust)** | (P0b-9 spike) | P1-1, P1-2, P1-3 (ingresses, egress), P1-4, P1-7, P1-8 | P2-2 (client) | P3-2 (transport), P3-4 (ingress), P3-7 (high-water mark, clone advert) |
| **C — desktop shell** | — | P1-6 | P2-4 (deep link) | P3-6 (re-point) |
| **D — ops / infra** | — | the lab rig with the real A3 | 🏗 P2-1/P2-3/P2-4 secrets, P2-2 ingress | 🏗 P3-4 `*.lgrai.app` DNS + certificate, regal (Part C.4) |
| **E — coverage (Part F)** | T-0, T-1, T-2 | T-3 | T-4, T-5 | T-6, T-7, T-8, T-9 |

**Critical path:** P0b-2 → P1-3 → P1-6 → P1 field (T-3) → P2-2 → P2-4 → P3-1 → P3-2 → P3-6 → P3-7
→ T-7 / T-9 → regal.

**Hard dependencies:**

| Before | After | Why |
|---|---|---|
| P0a-1 | P3-2 | mirror isolation needs org-scoped by-id routes |
| P0a-8 (both releases) | P3-4 | lgrai.app must ignore cookies from its subdomains before any subdomain serves a master |
| P0b-8 (both releases) | P3-6 | paths |
| P0b-7 | P1, and P0a-5 | masters cannot take scripts; P0a-5 is a migration |
| P0b-10 | the first master | bundles must not carry home state |
| P0a-5 | any fiscalised till on a master | |
| T-0 | T-3 | |
| T-6 | P3-6's regal use | moves are proven on global-eph first |
| T-7 and T-9 | Part C.4 | |

### B.8 Effort (rough)

| Phase | One developer | Calendar with lanes |
|---|---|---|
| P0a | 4–5 weeks | 2–3 weeks (P0a-8 runs beside P0b; it is needed only by P3-4) |
| P0b | 4–5 weeks | 3–4 weeks |
| P1 | 10–12 weeks | 6–7 weeks |
| P2 | 5–6 weeks | 4–5 weeks |
| P3 | 8–10 weeks | 6–7 weeks |
| Coverage, T-0…T-9 (lane E) | 11–15 weeks | alongside; about +1–2 weeks on the critical path |
| **Total to regal-pz on-prem** | **42–53 weeks** | **≈ 22–28 weeks** |

**The widest error bars:**
- **P1-1, P1-2, P1-3 and P1-8.** There is no `mongod`-as-a-service precedent here, and the ingress
  and updater design is new.
- **P3-4, the tunnel.**
- **T-0.** The host layer has never driven a guest, and roomler's first day of FR-61 found 35 field
  defects (`docs/vmtest.md:13`).

### B.9 Steps that touch production infrastructure (🏗)

| Step | What it touches |
|---|---|
| P2-1 | `NODE_TOKEN_SECRET` sealed in `lgr-secret` |
| P2-2 | ingress WebSocket timeouts for `/api/node/v1/uplink` |
| P2-3 | `LICENCE_SIGNING_KEY` sealed |
| P2-4 | `IDP_SIGNING_KEY` sealed |
| P3-4 | Cloudflare: the `*.lgrai.app` wildcard record; cert-manager: a DNS-01 issuer and the `*.lgrai.app` wildcard certificate; the ingress host rule |
| P3-8 | the `deploy-prod.sh` SUPTO-version gate for global |
| P1-7 / P1-8 | the `release` environment for `server-release.yml` (roomler's identity, FR-14.3) |
| T-0 | the vmtest hosts (zeus, mars) drive guests for the first time |
| T-3 / T-5 | `k8s-cluster-multi`: golden images (Ubuntu server, Windows 10, Server 2022, Server 2019, no-AVX) and the impairment verbs |
| T-4 | mars: the global-eph stack; the test domain (never under lgrai.app), its DNS and its DNS-01 wildcard certificate, **issued once and renewed**; dnsmasq split horizon |
| T-7 | jupiter: playbook 15's `vmtest-host` role (opt-in), used in announced windows only |
| T-8 | production: the org `lgr-fieldtest-onprem` and the anchor master; ephemeral node keys enabled on `lgr-fieldtest` |

### B.10 Kill switches, per step

| Step | Kill switch / rollback |
|---|---|
| P0a-1, P0a-3, P0a-6, P0a-7 | none needed: fixes. Revert the PR. |
| P0a-8 | release N (both cookie names) reverts cleanly; after N+1, a revert restores the plain names, which is harmless while no subdomain serves anything |
| P0a-2 | `PDF_RENDERER=md-to-pdf` for one release |
| P0a-4 | no key sent → today's behaviour (clients can stop sending it) |
| P0a-5 | the dual-write keeps old counters safe for a binary rollback |
| P0b-1 | `LGR_NODE_ROLE` defaults to `global` |
| P0b-2 | `HOME_GATE=off` (no home rows exist anyway); the Mongoose plugin logs instead of refusing under `HOME_GUARD=warn` for one release on global |
| P0b-3, P0b-4, P0b-5 | inert while no org has a foreign home |
| P0b-6 | the scan test can be marked expected for a script with an issue |
| P0b-7 | `MIGRATIONS_AUTO=false` |
| P0b-8 | release N only reads; release N+1's migration is reversible by its own down step for one release |
| P0b-9, P0b-10, P0b-11 | revert |
| P1-* | uninstall LGR Server; nothing on global changed |
| P1-8 | the auto-update toggle off (a manual update from a file still works) |
| P2-1 | revoke the node; `ephemeralKeysEnabled=false` |
| P2-2, P2-3 | link level Air-gapped |
| P2-4 | the login page hides "Sign in with LGR"; local credentials keep working |
| P2-5, P2-6, P2-7 | per-feature flags on the master (`relay.mail=false`, …) |
| P3-1, P3-2, P3-3 | link level Control (stops the mirror; the journal keeps capturing) |
| P3-4 | the tunnel is off per node (`tunnel=false`), and an address can be retired; read-only mode still works |
| P3-5 | read-only mode is off (the org at lgrai.app shows "on-prem, offline") |
| P3-6 | move back; a promotion needs a sys-admin and evidence |
| P3-7 | the restore lock cannot be switched off; it can only be lifted by evidence |
| P3-8 | per panel |

---

## Part C — Migration of today's LGR

### C.1 Code: what changes in existing paths, and why global does not notice

The rule: **an org with no `org_homes` row, and which never had a node, takes exactly today's code
path.**

| Existing path | Change | Why it is a no-op for cloud orgs |
|---|---|---|
| `AuthService` (`auth.service.ts:83`) + 7 `AppAuthService` copies (`:80`) | the home gate, by effect | `homeOf()` is `global` |
| Every Mongoose model | the home write guard | the home is here |
| Identity flows (`account.service.ts:35-46,127-128`; `identity.service.ts:290-336`) | skip foreign-home memberships | none exist |
| GET writers (`invoice-export.controller.ts:363-377`; `app-hub.service.ts:24-37`) | `assertHomeIsHere` | true |
| Scheduler org loops; retention sweep; migrations | filtered by home; independent starts | true |
| POS / cash sale / invoice issue / payment routes | an optional key on the document | no key → today |
| By-id routes | filter by `{_id, orgId}` | only a foreign id changes behaviour (404) |
| `sequence.service.ts:67-92` | УНП per device, with a dual-write | numbers continue above every issued one |
| PDF rendering (`base.pdf.ts`) | `setContent` + `pipe: true` | same layout |
| lgrai.app cookies (`session-cookie.ts`, `handoff-cookie.ts`, `oauth.controller.ts`) | `__Host-` names; ignored on same-site requests (P0a-8) | nobody is signed out: the SPAs use the tab's bearer token; a plain download link needs a fresh sign-in once, after the switch |
| File paths | relative, expand then contract | readers accept both forms |
| Outbound calls | timeouts | a slow provider fails instead of hanging |
| `config` | role; example secrets refused | role defaults to `global` |
| `backup-bundle.service.ts:62-79` | excludes FR-20 state | the collections do not exist on global orgs |
| Desktop shell | master kind; `trust.rs` (presence, updater); proxy; discovery | a desktop on lgrai.app uses the OS store as today |

**Global regression constraints** (FR README) are re-proven by the existing suites. CI also runs the
five import skills in dry-run mode against a seeded org on a P0 build.

### C.2 Data

- **Global gains:**
  - new collections only (A.5.1), plus `Org.homeEpochHighWater` and the new document fields;
  - `File.sha256`, backfilled;
  - the migrations `0001-relative-file-paths` (about 1,700 regal-pz rows) and
    `0002-unp-per-device`.
- **The master gains** the same, plus `repl_*`, `local_credentials`, `outbox`, `node_instance`,
  `entitlements` and `desktop_releases`. Replicated collections are created explicitly with pre- and
  post-images.
- **A move** copies documents with their `_id`s. These do not travel:
  - `User.password`;
  - `User.oauthProviders`;
  - `Identity` hashes;
  - `Org.settings.integrations`;
  - FR-20's own state.

  Global keeps the same documents as the mirror.

### C.3 Operations

| Today | With an on-prem org |
|---|---|
| Skills sign in at `https://lgrai.app --org regal-pz` | `--server https://regal-pz.lgrai.app`, signing in with the operator's **local password** set under their account (FR-20.40, FR-20.76) |
| Read-only investigations in the pod (`.scratch/*.ts`) | against the mirror on global (up to the watermark), or on the master |
| Direct-to-Mongo writers (`assign-din-tags`, `seed-products --no-clean`, `backfill-*`) | `lgr-server run-script <name>` on the master, **allow-listed and vetted only** (none touches an issued document, FR-20.26). The rest stay in the repository and run against global for cloud orgs only (`assertHomeIsHere`). |
| `deploy-prod` ships global | unchanged, plus the SUPTO-version gate; masters update from the feed after promotion to `stable` |
| A data migration = a script run by hand | a versioned migration every node runs, filtered by home |

### C.4 The regal rollout

#### C.4.1 Prerequisites at the shop

A checklist the field engineer signs:
1. **The master PC.**
   - Hardware: x86-64 with AVX (the installer checks), ≥ 8 GB of RAM, an SSD.
   - Windows 10/11 Pro, with BitLocker on.
   - A UPS, a DHCP reservation, and sleep disabled.
2. **A backup target:** a second disk or a USB drive, plus a monthly rotated drive taken off-site.
3. **The tills and office PCs** run LGR Desktop registered to lgrai.app (FR-14), with the Eltrade A3
   on its COM port.
4. **The network:**
   - tills and master on one LAN segment;
   - outbound 443 open;
   - the installer's firewall rule covers all profiles, restricted to the local subnet.
5. **НАП links.** Each device's link to НАП is its own data SIM (FR-20.49), with the operator
   recorded.
6. **What the answers of 2026-10-20 require** (FR-20 §12):
   - the accountant's written confirmation of the single allocator (Q5);
   - **PlusMinus keeps the A3** during the parallel run, and LGR's POS prints non-fiscal text until
     cutover (Q10);
   - LGR is declared to НАП before the master prints its first fiscal receipt (Q8);
   - regal-pz moves alone. The legal-entity question and a disjoint invoice range are needed
     before regal-sf (Q3, C.4.7).

#### C.4.2 The rehearsal, on a synthetic copy

1. The **synthetic, regal-shaped org** (FR-20.112, Part F.4.6) is moved to a lab master on the same
   model of PC.
2. It trades for a day with the WAN pulled.
3. It is restored from a backup (the restore lock), and moved back.
4. AC 17, 30, 31, 35, 49 and 54 are checked on it.

**Never use a clone of regal-pz.** It would put real customer data on a lab machine, and its bundle
paths would still point at regal-pz's real files.

#### C.4.3 The onboarding day (online, before the move)

1. The master is installed and registered at Full.
2. **On lgrai.app, under their account,** every regal-pz person sets a local password for the
   on-prem server, and each till operator also sets a PIN (FR-20.40). That works now, because local
   credentials are set on global.
3. The move wizard's preflight lists anyone who has not.
4. regal-pz's admin requests the address `regal-pz.lgrai.app`, and a sys-admin approves it on the
   Nodes page (FR-20.72). It starts answering at the flip.

#### C.4.4 The move

It runs after closing time; Saturday evening is the safest.
1. The POS day is closed (FR-09 Z-report), and no import is running.
2. The move wizard runs: preflight → freeze → copy → verify → flip → **global** re-points the
   desktops. It takes minutes for regal-pz: 66 MiB of documents and 76 MiB of files.
3. **On a till:** sign in with the **local password** with the WAN pulled. Open a POS session, sell
   one item non-fiscally, storno it, and close.
4. **From outside** (a phone on 4G): open `https://regal-pz.lgrai.app`, sign in with LGR, and read
   an invoice.
5. **The Прил. 32 update** is filed within 7 days, if LGR is declared by then (Q8).

#### C.4.5 The first trading days

- **Day 1.** Normal trading, with a 30-minute WAN pull at a quiet hour (AC 17 on site).
- **Every day.** PlusMinus runs in parallel and keeps the A3, and LGR's POS prints non-fiscal text
  (Q10). The daily compare-products reconciliation runs against the master, and is the go/no-go
  signal.
- **Day 7.** A 5-minute master power pull (AC 13 on site).
- **Cutover.** Once the reconciliation has been clean for the agreed period and LGR is declared
  (Q8), LGR takes the A3 and PlusMinus stops printing fiscal receipts. One system is on the device
  at any time, so no УНП ranges need declaring.

#### C.4.6 Rollback

**Criteria**, any one of:
- any duplicate number;
- any lost sale;
- mirror lag above 1 hour twice in a day with the uplink up;
- a stuck master.

**Procedure:**
- **If the master works:** the master → cloud move (FR-20.80) the same evening. The master re-points
  the desktops to lgrai.app.
- **If the master is dead:** promote the mirror (FR-20.81). That requires the attestation; the shop
  is told about the duplicate-number risk, and the last numbers are recorded from paper and the
  device before global issues any.

#### C.4.7 Then the other regal orgs

One site at a time, each with its own master (Q3, as answered):
- **regal-sf** goes next, with a master at the Sofia shop, once regal-pz has run clean for a month.
  Before it moves:
  - the legal-entity question is answered from the orgs' own invoices;
  - regal-sf's invoice range is confirmed disjoint from regal-pz's, and recorded in its sequences.
    PlusMinus already numbers the two shops apart.
- **`regal`** stays in the cloud until its role is settled.

### C.5 Exit and rollback per phase

| Phase | To undo it |
|---|---|
| P0a | Each step is a fix (B.10). The УНП dual-write keeps a binary rollback safe. |
| P0b | `MIGRATIONS_AUTO=false`. The path migration only after its reader has shipped for a release. |
| P1 | Uninstall LGR Server. No global state exists. |
| P2 | Revoke the node on global; link level Air-gapped on the master. |
| P3 | Move the org back to the cloud; link level Control. |
| P4 | A per-feature switch. |

---

## Part D — Risks

Likelihood (L) and impact (I) are scored 1–3.

| # | Risk | L | I | Mitigation | Owner |
|---|---|---|---|---|---|
| R1 | **Two homes** for one org → duplicate legal numbers | 1 | 3 | Epoch on every message; home record fails closed (FR-20.3); promotion on evidence with a series freeze (FR-20.81); restore lock and clone detection (FR-20.51); AC 49–51, 55 as CI chaos tests and vmtest cells | server |
| R2 | **`mongod` on Windows shop PCs:** AV/EDR quarantine, CPUs without AVX, full disks, unclean shutdowns | 2 | 3 | Preflight; signed binaries; journal on; UPS; disk alarm; nightly backup + mirror; vmtest with Defender on and a hard power-off | supervisor |
| R3 | **The tunnel** is the most new code with the least precedent | 2 | 2 | Last in P3; strict limits and metrics; read-only mode on lgrai.app covers "master offline" without it | global |
| R4 | **Version skew** breaks read-only views or replication | 2 | 2 | Expand-then-contract; `MASTER_MIN_VERSION`; the tunnel serves the master's own UI | release |
| R5 | **Automatic migrations:** a bad one runs on every master at once | 2 | 3 | Backup before migrate; migrations twice in CI; stable only after a week on global and beta masters; filtered by home | release |
| R6 | **Corporate proxies** break the uplink (PAC, authentication, TLS inspection) | 2 | 2 | Machine proxy resolution as the service; proxy authentication; OS trust store; the `corp-proxy` lane on Server 2022 and 2019 | supervisor |
| R7 | **Staff cannot sign in** during the first outage | 1 | 2 | Local credentials are set on lgrai.app **before** the move; the preflight refuses until everyone has one | rollout |
| R8 | **Cloud secrets leak** into a master package | 1 | 3 | Masters boot without them (D-12); `check-package.ts`; secrets scanning | release |
| R9 | **The shop's uplink is slow** | 2 | 1 | Pacing against interactive RTT; zstd; metadata-only option; measured in the rehearsal | rollout |
| R10 | **macOS server packaging** needs a certificate lgr lacks | 3 | 1 | Defer macOS server | release |
| R11 | **Licence undecided** → expiry blocks sales | 2 | 3 | Expiry never blocks reading, exports, the SUPTO export or the day close; 30-day grace; AC 60 | product |
| R12 | **Ops habits** (direct-to-Mongo against global for an on-prem org) | 2 | 2 | `assertHomeIsHere`; the Mongoose guard; the reconcile flags strays | ops |
| R13 | **A shop PC dies** with the only copy of the day's sales | 1 | 3 | Mirror whenever the line is up; nightly backup; standby master (P4); the device's КЛЕН holds the receipts | rollout |
| R14 | **SSPL obligations** misread | 1 | 2 | Legal review; the licence and a source offer | product |
| R15 | **SUPTO declaration** missed (an undeclared version on a master or on global; a topology change unfiled) | 2 | 3 | `supto` + `declared` gate for masters and global; the Прил. 32 panel and reminders; one compliance owner | product |
| R16 | **Org scoping of by-id routes** (P0a-1) lands late | 1 | 3 | P0a-1 before P3-2; the probe stays in CI | server |
| R17 | **НАП disagrees** with the replicated topology or the till-local database | 1 | 3 | A written query before P4 (Q8) | product |
| R18 | **The field harness stays "written, never run"** | 2 | 3 | T-0 first; it runs FR-14's lanes; the release gate needs a field-log entry; `report` flags mostly-NA runs | coverage |
| R19 | **A jupiter cell starves production storage** | 1 | 3 | Announced windows only (`lib/host.sh:86-89`); audit first; one guest | coverage |
| R20 | **A test cell damages production** | 1 | 3 | Destructive checks refused against `global=prod`; the anchor is never moved; synthetic data; `teardown/baseline`, `data-scan` | coverage |
| R21 | **The simulator passes where the hardware fails** | 2 | 2 | The manual A3 pass stays mandatory | rollout |
| R22 | **Bun on Windows as a 24/7 production server** has no precedent here (memory growth, handle leaks, timer drift) | 2 | 2 | The 72 h `soak` lane on Windows 11 and 10; memory and handle metrics on the status page; the supervisor restarts the API on a threshold | supervisor |
| R23 | **A master's security model regresses** (an ingress or header path reopens B1/B2) | 1 | 3 | AC 47 and AC 39 as permanent route-table and e2e tests; the security review checklist gains the node surface | server |
| R24 | **Org addresses are same-site with lgrai.app** (D-13 as decided): a compromised master serves convincing phishing at a real lgrai.app name, password managers offer lgrai.app passwords there, a cookie flood locks visitors out of lgrai.app, and slugs could be squatted for names like `login` | 2 | 2 | P0a-8 closes cookies and sessions; addresses only for licensed, sys-admin-approved orgs with unreserved labels; "Sign in with LGR" never asks for a password on an address, and lgrai.app's sign-in page says so; addresses can be retired at once | server + ops |

## Part E — Open questions, answers, and what each blocks

goran answered on 2026-10-20 (FR-20 §12 records each answer under its question).

| Question (FR-20 §12) | State | Blocks, or what the answer sets in motion |
|---|---|---|
| Q1 thin locals | **answered: yes** | nothing; D-3 stands |
| Q2 read-only lgrai.app while the master is offline | **answered: yes** | nothing; D-5 stands |
| Q7 the address | **answered: `<org slug>.lgrai.app`** | P0a-8 before P3-4; D-13 and FR-20.72 rewritten; R24 |
| Q3 which regal orgs, where | **answered as recommended** | regal-pz first and alone; regal-sf after a clean month, once its invoice range is confirmed disjoint (Part C.4.7) |
| Q5 the accountant | **answered as recommended** | a written confirmation on the move's preflight checklist (C.4.1) |
| Q8 НАП | **answered as recommended** | the written query goes now; LGR declared before any master prints a fiscal receipt; P4's offline till waits for the answer |
| Q10 PlusMinus and the A3 | **answered as recommended** | one system on the device at a time (C.4.1, C.4.5) |
| Q11 promotion evidence | **answered as recommended** | 24 h + attestation, as FR-20.81 has it |
| Q4 licence | **confirmed 2026-10-25, as proposed** (FR-20.55) | built in P2-3b |
| Q6 macOS Developer ID Installer certificate | open | the macOS server only |
| Q9 jupiter windows; the anchor master | open | T-7 / T-8 |

---

## Part F — Coverage: integration, e2e and the vmtest matrix on mars, zeus and jupiter

This part implements FR-20 §5.14 and D-14, at goran's request of 2026-10-19: *"add coverage with
integration & e2e test - via throwaway instances on mars, zeus, jupiter - similar like in roomler-ai
repo FR-61-vmtest-matrix.md"*. It was read against roomler-ai `docs/fr/FR-61-vmtest-matrix.md` and
`docs/vmtest.md` (`d71ad3cf4`), and against `lgr-deploy/vmtest/` (`b2455d3`).

### F.1 Three tiers

| Tier | Where it runs | What it proves | When |
|---|---|---|---|
| **1 — Integration** | `packages/tests`, in CI on the mars runner (`ci.yml` `test-and-build`, `vars.LGR_LINUX_RUNNER`), plus a `two-node` job | Each piece's contract, in-process (`MongoMemoryReplSet`, `packages/tests/src/setup.ts:23`); the node protocols end to end, through the two-node harness | Every PR; `two-node` on PRs touching `packages/{node,migrations,server}` or the shell |
| **2 — E2E** | Playwright, `packages/e2e` (`playwright.config.ts`, `BASE_URL`-driven), in the pinned container | The UI flows FR-20 adds: projects `master` and `node` | In CI against the harness; in every field run against throwaway instances |
| **3 — Field** | `lgr-deploy/vmtest` lanes on throwaway VMs and container stacks on zeus, mars and jupiter | That it **just works** on a clean OS, from the signed artifact, on a real topology | On demand; the release gate; scheduled once stable (Q9) |

**All tiers speak one verdict:**
- `LGRTEST-RESULT <check> PASS|FAIL|NA <detail>` and `LGRTEST-METRIC <name> <value> <unit>`;
- **a missing result is `FAIL`** (`lgr-deploy/vmtest/README.md`);
- a check after an earlier `FAIL` in the same cell is `NA "not reached"` (roomler FR-61 P9,
  `lib.sh lift_verdicts`);
- silence without an earlier failure stays `FAIL`.

### F.2 The two-node harness (tier 1)

```
packages/tests/src/two-node/
  harness.ts      boots and tears down the processes below; exposes handles to tests
  chaos-proxy.ts  Bun TCP proxy: drop() · blackhole() · delay(ms) · throttle(Bps) · flapAt(points)
  tls-front.ts    a local TLS/WSS terminator with a test CA, so the uplink speaks WSS as in prod
  fixtures.ts     the synthetic org (small preset), node registration, a paired stub desktop
```

```
MongoMemoryReplSet A ◄── global API (bun unified.ts, LGR_NODE_ROLE=global) ◄── tls-front
MongoMemoryReplSet B ◄── master API (bun unified.ts, LGR_NODE_ROLE=master, front port + control socket)
lgr-server dev  (ingresses + uplink + tunnel; no mongod, no service)
    ──interactive/bulk──► chaos-proxy ──► tls-front ──► global API
```

- **`lgr-server dev`** is the real supervisor without service or `mongod` management. CI already
  builds Rust (the `clippy` job). Before P2-2 lands, a TypeScript double of the uplink stands in.
- **It proves:**
  - AC 2–5 and AC 23, 25, 26, 27 (with an injectable clock);
  - AC 29–40;
  - AC 41;
  - AC 47–57 at the protocol level.

### F.3 The e2e projects (tier 2)

| Project | `BASE_URL` | Specs |
|---|---|---|
| `master` | a master (LAN ingress, via the desktop proxy or a test client with a desktop token) | `master-setup.spec.ts`: console token, no default credentials, register/orgs refused · `master-local-signin.spec.ts`: local password, PIN pad, backoff, refused through the tunnel · `master-status.spec.ts`: status page, Прил. 32 panel, restore-lock banner · `master-desktops.spec.ts`: pairing code with six words |
| `node` | global | `servers.spec.ts`: register a node, link levels, revoke (the shop keeps selling) · `move-wizard.spec.ts`: preflight (missing credentials refused) → freeze → flip → done, plus an abort · `promote-wizard.spec.ts`: evidence required, duplicate-number warning, series freeze · `readonly-mirror.spec.ts`: on lgrai.app's origin, banner, writes 409, reports work, the node address shows only a notice · `tunnel-remote-edit.spec.ts` · `idp-signin.spec.ts` · `onprem-credentials.spec.ts`: set on the account page; a password equal to the global one is refused |

- **Cells select by exact name** (`E2E_NODE_NAME`, `E2E_ORG_SLUG`), FR-61's lesson.
- **Specs are env-gated.**
- **The Playwright version** is pinned by the container image tag.

### F.4 The field lanes (tier 3)

#### F.4.1 What each host does

| Host | Role | Rail |
|---|---|---|
| **zeus** | Shop LANs (masters, locals, simulators behind virtual serial pairs); the anchor master; `soak` | roomler's default host too; sequential; `vmtest-audit` first |
| **mars** | **global-eph** (container stack); **remote-user** (Playwright); **corp-proxy** (mitmproxy); overflow guests; the image just built | `compose down -v` at the end of every run |
| **jupiter** | The second shop (`two-shops`), and the "lost" master (`restore-and-lost`) | **Carries production storage:** announced windows only (`VMTEST_JUPITER_WINDOW`; `lib/host.sh:86-89`); one guest |

#### F.4.2 Topology

```mermaid
flowchart LR
  subgraph ZEUS["zeus"]
    subgraph LANA["vmtest-net A — shop 1 LAN"]
      M1[master VM<br/>LGR Server]
      L1[local VM — till<br/>LGR Desktop + simulator]
      L2[local VM — office]
    end
    WA{{"WAN shaper A (routed uplink only)<br/>cut · throttle · latency · loss · cgnat"}}
    LANA --- WA
    ANC[anchor master<br/>lgr-fieldtest-onprem]
  end
  subgraph JUP["jupiter (announced window)"]
    subgraph LANB["vmtest-net B — shop 2 LAN"]
      M2[master VM 2]
    end
    WB{{WAN shaper B}}
    LANB --- WB
  end
  subgraph MARS["mars"]
    GE[global-eph<br/>lgr image role=global + mongo rs + TLS front + stubs]
    RU[remote-user<br/>Playwright container]
    CP[corp-proxy<br/>mitmproxy + PAC + proxy auth]
  end
  WA -- uplink --> GE
  WB -- uplink --> GE
  RU -- "https://slug.test-domain" --> GE
  ANC -- "uplink (Full)" --> PROD[(lgrai.app<br/>org lgr-fieldtest-onprem)]
```

- **Split-horizon DNS.** dnsmasq on each `vmtest-net` answers the test domain with global-eph's
  address.
- **The test domain's wildcard certificate** is real (DNS-01), issued once and renewed. Guests trust it
  through their unmodified OS store. The corporate lane alone adds mitmproxy's root to the machine
  store, as GPO would.

#### F.4.3 Golden images

| Image | Source | Used by |
|---|---|---|
| Win11 x86_64 | **roomler's** (autounattend, OVMF + swtpm) | masters (`msi`), locals |
| Win10 x86_64 | new, from roomler's bake recipe | masters (`msi`), locals |
| Ubuntu 24.04 GNOME Wayland | **roomler's** | locals (`deb`) |
| Ubuntu 24.04 server | new: cloud-init, Docker, k3s | masters (`deb`, `compose`, `k8s`) |
| Windows Server 2022 and 2019 | new: autounattend; AppLocker defaults; mitmproxy root in the machine store; machine proxy by PAC with authentication | `shop-corp` masters |
| no-AVX | the Ubuntu server and Win11 images booted with `-cpu Westmere` | `no-avx` (`.deb` and MSI) |
| macOS arm64 | roomler's tart golden (opt-in) | deferred with Q6 |

**Inherited traps** (roomler `docs/vmtest.md`; `lgr-deploy/vmtest/README.md`):
- the +3 h Win11 clock means `clock-skew` runs before the `w32time` resync;
- `$ErrorActionPreference='Stop'` turns native stderr into a terminating error;
- `.ps1` files must be ASCII;
- `domifaddr --source arp`;
- wait for cloud-init, DNS and a free dpkg lock;
- never branch on a piped exit status.

#### F.4.4 global-eph: the throwaway global

A compose stack on mars, fresh for every run:
- **the services:**
  - the `lgr` image under test, with `LGR_NODE_ROLE=global`;
  - `mongo:7` as a replica set;
  - a TLS front routing by `Host`;
  - stubs that record what they were asked: SendGrid, the LLM (`packages/e2e/scripts/ocr-stub.ts`),
    the VAT lookup, and Stripe webhooks for AC 33;
- **throwaway secrets,** per run: `NODE_TOKEN_SECRET`, `IDP_SIGNING_KEY`, `LICENCE_SIGNING_KEY`. The
  test package build embeds the test IdP and licence public keys, through a build flag that the
  release workflow refuses;
- **the lifecycle:** `up` → seed (F.4.6) → register masters with ephemeral node keys → cells →
  `down -v`;
- **isolation:** it never connects to production, and production never connects to it.

#### F.4.5 Impairments (FR-20.110), on the host

| Verb | Implementation | Used by |
|---|---|---|
| `wan cut` / `restore` | nftables drop on the **routed** forward path from the lane bridge to the outside interface (`iifname <bridge> oifname != <bridge>`), so bridged LAN traffic is untouched even with `br_netfilter` | `wan-cut-day`, `read-only`, `pin-offline`, `outbox-30d`, `desktop-update-offline` |
| `wan throttle <rate>` / `latency <ms>` / `loss <pct>` | `tc` `tbf` + `netem` on the uplink egress; **an IFB device for the upload direction** | `catalog-flood`, `mirror-latency`, `chaos` |
| `wan cgnat` | a second NAT namespace | `shop-linked` variant |
| `lan cut <guest>` / `loss <guest> <pct>` | the guest's vnet | `cable-pull`, flaky Wi-Fi |
| `lan drop-multicast` | nft bridge family: 224.0.0.251 and ff02::fb, UDP 5353 | `shop-corp` |
| `power-pull <guest>` | `virsh destroy` | `power-pull`, `restore-and-lost` |
| `snapshot-revert <guest>` | `virsh snapshot-revert` | `restore-and-lost` (AC 49) |
| `clone <guest>` | boot a second guest from the same disk image | `restore-and-lost` (AC 50) |

These are new verbs on `vmtest-net` in `k8s-cluster-multi`. `host_cut_network` /
`host_restore_network` (`lib/host.sh:242-250`) call them.

#### F.4.6 The synthetic org

`scripts/seed-fieldtest.ts --seed <n> --preset small|regal`:
- it is deterministic;
- it refuses any target outside a slug allow-list;
- the **`regal` preset** is regal-pz's shape (FR-13 §2.1): 23k products with Cyrillic fastener names
  and tags, 2k contacts, 550 invoices, 900 movements, POS sessions, and 1.5k files of about 76 MB,
  generated by the product's own renderers.

**No real customer data, ever.** `data-scan` (AC 45) checks.

### F.5 The check catalogue

A cell is `lane/method/type@host#check`:
- `type` is one of `airgapped`, `control`, `full`;
- `method` is one of `msi`, `deb`, `compose`, `k8s`;
- checks run in the order listed;
- a cell that cannot exist is `NA` with its reason.

| Check | Asserts | How | AC | Lanes |
|---|---|---|---|---|
| `clock-skew` | tokens mint on a +3 h guest; skew flagged | before the resync | 13 (P1 boot), FR-20.22 | Windows |
| `preflight` | refusal with a reason; nothing installed | installer exit code, log, files | 14 | `no-avx` (`.deb` and MSI), low-RAM, network-path |
| `install` · `signature` | silent install; Authenticode `G ROX LTD` / GPG `.asc` / image digest; a tampered package refused | in the guest | 13, 59 | every master |
| `service-boot` | after a reboot with nobody signed in, LAN-ready within 60 s; firewall rule on all profiles | `virsh reboot`; poll `:4443` from a local | 13 | every master |
| `mongod-private` · `lan-auth` | `mongod` closed to the LAN; 401 without a desktop token; throttle by socket address | from a local guest | 15 | every master |
| `ingress-control` | `/internal/*` and `/api/setup/*` → 404 via LAN and tunnel; forged `X-LGR-*` stripped; setup needs its token | from a local and from remote-user | 47 | every master; `shop-linked` |
| `ws-lan` | `/ws/fiscal-bridge`, `/ws/desktop`, `/ws/tasks` work through the LAN ingress and the tunnel | guest driver + remote-user | 48 | `shop-*` |
| `setup` | no default credentials; first admin per setup; register/orgs refused | e2e `master` | 47 | every master |
| `discover` · `pair` · `pin-forged` | DNS-SD lists the master (or, with multicast dropped, the typed address works); six-word pairing; a rogue server at the master's address refused | guest drivers; a rogue container | 16 | `shop-*` |
| `rediscover` | after the master's address changes, the tills find it again by nodeId | change the DHCP lease | 16 (FR-20.28) | `shop-standalone` |
| `proxy` | wrong `Host` or missing launch secret refused | guest driver | 16 (FR-20.32) | locals |
| `bridge-lan` | a POS sale prints on the simulator through the master, unaffected by `wan cut` | simulator log + API | 17 | `shop-*` |
| `unreachable` | master stopped → the named page with the кочан hint; recovers | CDP / screendump | 17 (FR-20.33) | locals |
| `wan-cut-day` | a scripted trading day with the WAN cut (POS + receipts, consecutive invoices, cash sale, goods receipt, day close) | CDP-driven till + API; latency metrics | 17 | `shop-standalone`, `shop-linked` |
| `no-external-wait` | no business request waits on DNS or an external call during the cut | request timings + host pcap | 17 | the same |
| `cable-pull` | a local's LAN cut mid-sale + retry → one sale, one print | `lan cut` + idempotency key | 18 | `shop-*` |
| `crash-mid-print` | the API killed between save and print; retry → one sale, one УНП, one receipt | kill via the supervisor's control socket | 57 | `shop-*` |
| `power-pull` | master destroyed mid-day → back; last committed sale present; stale tasks failed | `power-pull` + API | 13 | `shop-*` |
| `update-window` | update deferred while POS is open; installed in the window; a forced health failure switches back from disk with the WAN cut | test feed + health hook | 19, 59 | masters (`msi`, `deb`) |
| `backup-local` | nightly bundle + uploads on the second disk, restore-verified | second virtual disk | 20 | masters |
| `clock-push` | OS clock set 3 days wrong, NTP blocked → nothing pushed to the device; a person asked | guest clock + simulator log | 58 | masters |
| `restore-lock` | restore a backup with the WAN cut → legal series locked until device and person evidence; snapshot revert + writes → detected | `snapshot-revert`, a restore, simulator | 49 | `restore-and-lost` |
| `clone` | two guests from one image → both lock and alarm | `clone` | 50 | `restore-and-lost` |
| `link-control` | registered; uplink up; with relays off, global-eph's channel record of the day holds no org document; with mail on, only mail | global-eph metrics | 26 | `shop-linked`/control |
| `revoke-continues` | revoking the node stops the uplink; the tills keep selling; the day close works | API + simulator | 53 | `shop-linked` |
| `proxy-pac` | the uplink links through mitmproxy via PAC with proxy authentication, and mitmproxy saw it | corp-proxy log | 22 | `shop-corp` |
| `idp` · `pin-offline` · `cred-tunnel` | "Sign in with LGR" → a master session; with `wan cut` the local credential works and the global password does not; local sign-in through the tunnel refused | e2e + guest | 24, 65 | `shop-linked`, `shop-prod` |
| `revocation` | a password change on global ends master sessions within 60 s | API timing | 25 | `shop-linked` |
| `no-secrets` | no hash (`$argon2`, `$2a/b/y$`) or token in any message or move bundle | global-eph message log | 23 | `shop-linked` |
| `outbox-30d` | `wan cut`; master clock +30 d; on reconnect, the mail stub receives each message once | guest clock + stub | 27 | `shop-linked` |
| `desktop-update-offline` | a local updates its desktop from the master under `wan cut` | versions before and after | 28 | `shop-linked` |
| `version-skew` | a master below `MASTER_MIN_VERSION` keeps updates, has replication refused, updates itself | a second TEST build, signed with the run's keys and offered by global-eph | 61 | `shop-linked` |
| `licence-expiry` | past grace: reading, exports, the SUPTO export and the day close still work | licence with a past expiry | 60 | `shop-linked` |
| `residency` | setup refuses an off-site destination outside BG/EU; Drive only with an attested EU region | setup API | 62 | masters |
| `capture` | `bulkWrite`/`updateMany`/raw writes on the master appear on the mirror | an allow-listed test script | 29 | `shop-linked`/full |
| `mirror-latency` | METRIC p95 < 5 s | timestamps | 30 | the same |
| `catalog-flood` | 23k products mirrored within 15 min at `throttle 10mbit`; interactive p95 < 2 s meanwhile | script + remote-user probes | 30 | the same |
| `chaos` | random kills (master API, supervisor, global-eph containers) and WAN flaps → digests equal | chaos schedule + digest compare | 31 | the same |
| `forged-pages` | forged pages (other org, stale epoch, bad chain, `..` path) refused and alarmed | a test client with the node's credential | 32, 52 | `shop-linked` |
| `split-docs` | a Stripe-stub webhook on `Org.subscription` survives; `FiscalDevice.status` never mirrored; an unsanctioned membership is inert | API reads | 33 | `shop-linked`/full |
| `remote-edit` · `read-only` | an edit through the node address lands on the master and the tills; under `wan cut`, lgrai.app serves read-only on its own origin (reports work), and the node address shows only a notice | e2e `node` from remote-user | 34, 4, 56 | the same |
| `files` | every file opens from the mirror by content; a metadata-only org moving back transfers every file first | API + file hashes | 63 | the same |
| `move-roundtrip` | cloud → master → cloud on global-eph; one gapless series; digests equal; local credentials work after the move with the WAN cut; desktops keep their ids; the bridge prints without re-registering | move wizard (e2e) + API | 35, 54 | `shop-linked`/full |
| `home-hold` | a deleted `org_homes` row → `hold`; global restored from a pre-move dump → `hold` until the node reconnects; no FR-20 state in a bundle | global-eph DB ops | 55 | `shop-linked` |
| `restored-merge` | restore a 2-day-old backup → pages refused → re-seed from the mirror; deleted documents stay deleted; nothing on the mirror deleted; no number re-issued | guest restore + API | 36 | `restore-and-lost` |
| `lost-master` | promotion refused without evidence or before 24 h; after promotion, series frozen until the last numbers are recorded; the jupiter master returns → fenced → export above the cutoff → audited import; a collision → credit note + re-issue | `power-pull` + API + e2e | 37, 51 | `restore-and-lost` |
| `tenant-node` | master A cannot replicate into, tunnel to or control org B, even with forged frames | test client with A's credential | 38 | `two-shops` |
| `cookie-domain` | no `Domain=` reaches the browser; `__Host-` host-only session cookies; no global token on an org address; a cookie planted by an address's JavaScript with `Domain=<test domain>` is ignored by global-eph; a same-site request carrying the global-eph session cookie answers 401, while the OAuth sign-in still works; an anonymous API request to an address gets 401 from the edge; a reserved, unlicensed or unapproved label gets no address | browser cookie jar + storage; a planted-cookie page served by the master | 39 | `shop-linked`/full |
| `people` | an Air-gapped master manages people locally; a linked master refuses person edits | e2e `master` | 64 | `shop-standalone`, `shop-linked` |
| `no-third-party` | a crawl of every SPA on a master finds no external origin | crawler | 66 | every master |
| `supto-hold` | a release flagged as an undeclared SUPTO version is not installed | test feed | 40 | masters |
| `soak` | 72 h of synthetic trading: memory, handles and logs within budget; a nightly backup and an update inside the window | metrics | 13, 19, 20 | `soak` |
| `prod-ingress` | through the anchor: the anchor org's address `lgr-fieldtest-onprem.lgrai.app` and the `*.lgrai.app` certificate, a remote edit, a password sign-in through the real IdP (`oauth-browser` is `NA` headless) | remote-user against lgrai.app | 30, 34 | `shop-prod` |
| `teardown/baseline` | no guest left; global-eph down; both field-test orgs at baseline; production health green | polled for 3 min | 43 | every run |
| `jupiter-window` | no jupiter cell outside an announced window | orchestrator log | 44 | every run |
| `data-scan` | no production org's ids or slugs on any throwaway database | scan before teardown | 45 | every run |

### F.6 Verdict and the regression lifecycle

`lgr-deploy/vmtest` already writes `results.tsv` and `LATEST`, and reads `expected-failures.txt` with
its two kinds of entry. It gains roomler's P9 behaviour, **implemented, not described**:
- **one isolated re-run** of a failing cell, on a fresh guest, before anything is filed
  (`VMTEST_RERUN=0` skips it);
- **one `gjovanov/lgr` issue per condition**, titled exactly `vmtest: unexpected failure in
  <lane/method/type#check>`;
  - it is matched by client-side string equality over the open-issue listing, never by search;
  - a repeat failure comments on the issue;
  - the first run that sees every condition green closes it;
- **`triage --run-dir`** re-evaluates a finished run without guests (`VMTEST_FILE_ISSUES=0` makes it
  a dry run);
- **redaction** of everything sent to GitHub;
- **`report`** warns once `NA` passes a quarter of the cells.

### F.7 Safety rails

| Rail | How it is enforced |
|---|---|
| jupiter only in an announced window | `host_check_rails` refuses without `VMTEST_JUPITER_WINDOW`; the default lane set never includes jupiter |
| One guest per host | `vmtest-audit`; `tmux ls` / `virsh list` for a parallel roomler or LGR run; never `destroy --all` while another run may be live |
| Destructive cells never touch production | the orchestrator refuses destructive checks (moves, promotion, chaos, restore, clone, clock advance, version skew) against `global=prod`; the anchor is never moved, promoted or restored |
| Production at its baseline | ephemeral node and desktop keys; nodes reaped after 24 h of silence (longer than any cut), desktops after 15 min; `teardown/baseline` |
| No real data | the generator's allow-list; `data-scan` |
| global-eph shares nothing with production | its own Mongo, secrets, test domain (never under lgrai.app) and certificate; stubs; the test-key build flag is refused by the release workflow |
| Never `restart` an ephemeral daemon whose row the cell still needs | stop → enroll → one clean start |

### F.8 Steps

| Step | Phase | What | Size |
|---|---|---|---|
| **T-0** 🏗 | P0 | Reconcile `lgr-deploy/vmtest/lib/host.sh` with roomler's host capability on zeus and mars. **Run FR-14's desktop lanes for the first time**, and fix what breaks, with fail-first evidence. | M–L |
| **T-1** | P0 | The two-node harness, the chaos proxy, the TLS front, the TS uplink double; the `two-node` CI job | M |
| **T-2** | P0 | `scripts/seed-fieldtest.ts` and `data-scan` | M |
| **T-3** 🏗 | P1 | `shop-standalone` (Win11 + Win10 MSI, `deb`, `compose`, `k8s` on k3s), `no-avx` (`.deb` + MSI), `soak`; goldens; master and local drivers; LAN verbs, `power-pull`, `snapshot-revert`, `clone`; the e2e `master` project | L |
| **T-4** 🏗 | P2 | global-eph on mars (compose, TLS front, test domain + certificate, dnsmasq, stubs); WAN verbs with IFB; `shop-linked` at Control; ephemeral node keys | L |
| **T-5** 🏗 | P2 | `shop-corp`: Server 2022 and 2019 goldens, corp-proxy (PAC, proxy authentication, machine-store root), AppLocker, `drop-multicast` | M |
| **T-6** | P3 | `shop-linked` at Full (`capture` … `supto-hold`); remote-user; the e2e `node` project | L |
| **T-7** 🏗 | P3 | jupiter: playbook 15 (opt-in); `two-shops`, `restore-and-lost`, first in an announced window | M |
| **T-8** 🏗 | P3 | `shop-prod`: the anchor master on zeus, home of `lgr-fieldtest-onprem` at Full, on the beta channel | M |
| **T-9** | P3 | The lifecycle for real; the release gate in `server-release.yml`'s promote step; the `lgr-vmtest` skill | M |

**How the phase steps map onto these:**
- P1-11 = T-3 against the P1 build;
- P2-8 = T-4 + T-5;
- P3-9 = T-6 + T-7 + T-8, then T-9, then Part C.4.

### F.9 Driving it

From the dev box via mars, always in `tmux` with the output `tee`d:

```bash
./vmtest/lgr-vmtest.sh bake --lane shop-standalone --host zeus
./vmtest/lgr-vmtest.sh run --lane shop-standalone --method msi --type airgapped --host zeus
./vmtest/lgr-vmtest.sh run --lane shop-linked --type full --host zeus+mars
VMTEST_JUPITER_WINDOW="2026-11-07 20:00-23:00 announced in #ops" \
  ./vmtest/lgr-vmtest.sh run --lane restore-and-lost --host zeus+jupiter+mars
./vmtest/lgr-vmtest.sh report
VMTEST_FILE_ISSUES=0 ./vmtest/lgr-vmtest.sh triage --run-dir ~/lgr-vmtest/<stamp>
```

---

## Part G — What the independent review changed (2026-10-19)

The brief asks that evidence against a decision be stated, not quietly planned around. The first draft
was reviewed adversarially: about 50 anchors were checked against the code, `node_modules`, roomler-ai
and lgr-deploy. These are the changes, and why.

### G.1 Blockers

| Finding | Evidence | Change |
|---|---|---|
| **B1 — loopback trusted while the tunnel replays the internet onto it** | The tunnel replayed requests to the API's loopback port carrying the internal secret, so `/internal/repl/page`, `/internal/shutdown` and setup were reachable from the internet. A second `Bun.serve` fed by `app.handle` has no WebSocket handlers: Elysia 1.4.29 upgrades through `app.server`. | **D-15**; FR-20.16 and FR-20.18 rewritten. The supervisor owns every ingress and stamps the source; control moves to a socket that is not a TCP port; the setup token; AC 47, 48. |
| **B2 — global sessions on a node origin** | `POST /auth/switch` (`auth.controller.ts:232-245`) enters any org with a token carrying `iid`, and the node origin runs the master's code when it returns. | **D-5** amended; FR-20.75 rewritten. Read-only mode lives on lgrai.app's origin, and the node address shows only a notice; AC 34 and 39 extended. |
| **B3 — restored, reverted or cloned masters re-issue numbers** | The instance epoch was regenerated only by the supervisor's own restore. Overlapping seqs were acked "without writing", and Air-gapped masters had no witness at all. | FR-20.51 extended (restore lock driven by outside witnesses, clones); FR-20.64 (hash chain); FR-20.71 (re-seed, not merge); AC 49, 50. |
| **B4 — promoting a partitioned but alive master** | The dialog stated loss, not duplicate numbers; the fence cutoff was undefined; a collision had no remedy. | FR-20.8 (cutoff in the refusal); FR-20.81 (evidence, series freeze, replacement); FR-20.84 (credit note + re-issue); AC 51. |
| **B5 — blobs written where the master says** | `<UPLOAD_DIR>/<relative path>` taken from a page, in a pod that runs as root; a global `blob-want` acting as an existence oracle. | FR-20.66 and FR-20.69: content-addressed per org, path validation, per-org `blob-want`; AC 52. |

### G.2 Major findings

| Finding | Change |
|---|---|
| A revocation (4403 → exit 7) stopped the shop | FR-20.52 and FR-20.94: a refusal stops only the link; exit 7 is redefined (A.3); AC 53 |
| Desktop updater and presence would not trust a master's CA | FR-20.31: one trust client for everything; P1-6 touches `presence.rs:115` and `install.rs:371,391-397` |
| The onboarding day was impossible (no memberships before the move); re-point came from the wrong side; new desktop ids broke `bridgeDesktopId`; files lost on the way back | **D-6** amended; FR-20.40 (credentials set on lgrai.app), FR-20.79/80/82 (re-point by the connected side, ids kept, file drain); AC 54 |
| A missing home row failed open; FR-20 state went into bundles; the cache was per process | FR-20.3 (two records, `hold`, the highest epoch wins, bundle exclusions); FR-20.4 (allocation checks the home in its transaction); AC 55 |
| Global migrations, retention and enrollment wrote mirrored data | FR-20.4 (Mongoose write guard), FR-20.5 (sweeps, migrations, enrollment); AC 56 |
| The apply did not fit `Org`, nested splits, `mirrorBlob` or `ExchangeRate`; duplicate keys aborted pages | FR-20.62, 20.63, 20.65: `Org` by `_id`, dotted leaf paths, mirror state outside documents, documents with no org never journaled, collision → delete + insert + resend |
| A master could inject memberships into global | FR-20.63: `identityId` only where global sanctioned it; pages projected on the master |
| Capture could miss writes (lazy collections, `$setOnInsert` reseed) | FR-20.15 (explicit creation), FR-20.61 (full re-journal, journal epoch, `{coll, docId}` index) |
| The restore merge resurrected deleted documents; a new PC was undefined; node secrets were in no backup | FR-20.71 (re-seed), FR-20.81 (replacement), FR-20.21 (what no backup holds) |
| Idempotency did not survive a crash; key not bound to the body | FR-20.37: key on the document, fiscal state, query the device on resume, body hash; AC 7, 57 |
| Read-only mode broke POST reports and exports | FR-20.4: gate by effect with `readOnly` routes |
| Control contradicted the relays | **D-9** amended; FR-20.54; AC 26 |
| The hash scan looked for bcrypt; keys were trusted on first use; a local password could equal the global one; PIN lockout was a DoS; a 32-bit pairing comparison; person edits on a linked master | FR-20.44 (argon2 patterns), FR-20.39 and FR-20.55 (keys built in), FR-20.40 (inequality check, LAN-only, backoff), FR-20.29 (six words), FR-20.42 (person edits on lgrai.app); AC 23, 64, 65 |
| Service-account proxy discovery; API egress outside the OS store; the firewall profile; hanging calls; DHCP changes; bufferbloat | FR-20.53 (machine proxy, authentication, egress through the supervisor, timeouts), FR-20.92 (all profiles), FR-20.28 (find by nodeId), FR-20.52 (pacing) |
| The updater: helper trusting staged files; networked rollback; a failed MSI leaving the server stopped | FR-20.11 and FR-20.20: helper resolves and verifies itself, versioned directories, local rollback, confirmation; AC 59 |
| P0 migrations not rollback-safe | FR-20.45 (dual-write), FR-20.24 (expand then contract) |
| Legal: `run-script` shipped invoice-altering tools; the SUPTO gate covered masters only; no remote inspection path off-site; the 2-hour rule was claimed but absent; the vault claim was false; Drive residency; unverified clock pushes | FR-20.26 (vetted allow-list), FR-20.50 (global too), FR-20.47 (remote inspection path), FR-20.49 (rule is new), FR-20.21 (org key pair for the vault, Drive only with an EU region), FR-20.22 (verified clock only); AC 58, 62, 66, 67 |
| Coverage gaps (Air-gapped, k8s, Win10, Server 2019, MSI no-AVX, soak); requirements without ACs; kill switches; missing failure modes | FR-20.109 and FR-20.111 (cells), AC 47–67, B.10, A.10, R22 |

### G.3 Minor findings, fixed in place

- **Anchors:**
  - org creation is `services/src/biz/auth.service.ts:193-198` and `auth.controller.ts:81`;
  - `background/task.service.ts`, not a 47–145 range;
  - `account.service.ts:45`;
  - `POSTransaction.unpNumber`.
- **The `/ws/desktop` pattern note** (P0a-3).
- **Consistency:**
  - the `fenced` and `hold` states;
  - the Westmere CPU model everywhere;
  - `master_outdated` as a control message;
  - the `mongod` port chosen at install;
  - the T-6 dependency;
  - the calendar sum;
  - the LAN listener's default;
  - the tunnel's path wording;
  - "Air-gapped" replacing "standalone" as a link level.
- **`pipe: true`** for Chrome.
- **vmtest details:** the routed cut, IFB, certificate reuse, the 24 h node reaper, and the harness's
  TLS front.
- **The rehearsal uses synthetic data,** not a regal-pz clone.

### G.4 The owner's answers (2026-10-20)

goran answered FR-20 §12 the day after the review. Most answers confirm the draft. One changes a
decision:

| Answer | What changed |
|---|---|
| **Q7: the address is `<org slug>.lgrai.app`**, e.g. `regal-pz.lgrai.app` | **D-13 reversed.** The first draft put masters under a separate registrable domain on the Public Suffix List, with random labels, because a subdomain is same-site with lgrai.app. The decision keeps the brand and a memorable address. The plan now hardens lgrai.app itself (P0a-8: `__Host-` cookies only, none accepted on same-site requests, CORP and origin-keyed agent clusters). Addresses are issued only to licensed, sys-admin-approved orgs with unreserved labels (P3-4), and the edge answers anonymous API requests itself (FR-20.78). What hardening cannot remove is recorded as R24 and in D-13. The Public Suffix List submission is gone from P2-1, and the test domain must not be under lgrai.app (T-4). |
| Q1 thin locals, Q2 read-only while the master is offline | Confirmed; no change. |
| Q3, Q5, Q8, Q10, Q11 "per your recommendation" | Recorded in FR §12 and carried into Part C.4: regal-pz first and alone, the accountant in writing, НАП queried now and LGR declared before the first fiscal receipt, one system on the A3 at a time, 24 h + attestation. |
| Q4 "make a proposal" | FR-20.55 now holds one: Enterprise, priced per user; 30 days of grace; then no new sessions or documents, at a day boundary; never blocking closing, refunds, payments, exports or leaving. It awaits confirmation. |

---

## Progress

| Step | State | PR |
|---|---|---|
| P0a-1 every by-id route scoped by org | done 2026-10-23 | Merged from its private fork; deployed in `v20261023-f8afae854508`. Prod smoke: another org's document answers 404 to GET and PUT; an update operator in a body answers 422 |
| P0a-2 PDF rendering that opens no socket | done 2026-10-23 | Merged from its private fork; deployed in `v20261023-f8afae854508`. Prod: invoices print (140 KB, ~3 s), and the pod listened only on 4001 while six PDFs rendered. Follow-ups: #184 gives every render a deadline (deployed `v20261023-5fe108e268ba`); #185 drives Chrome over its loopback WebSocket, because Bun loses CDP messages on the pipe (10 of 60 renders stalled in the production image; 0 of 100 over the WebSocket). With #185 a render opens one socket, Chrome's own, on 127.0.0.1, on every OS: P1 needs it closed on a master |
| P0a-8 `__Host-` cookies, same-site guard, isolation headers | done 2026-10-24 | #183, deployed `v20261023-e687faca95ab`. Prod field test 13/13: both cookie names set (`__Host-auth` Secure, `Path=/`, no Domain), a `Sec-Fetch-Site: same-site` request is not authenticated by the cookie while a cross-site navigation is, CORP and `Origin-Agent-Cluster` on API and SPA answers, `__Host-oauth_state` on the OAuth start, sign-out clears both names. It exposed an Elysia bug on Bun 1.3.10: a JSON answer that sets two cookies went out as text/plain (#186). Release N+1 (#194, deployed `v20261024-add485196a2a`) reads and writes only the `__Host-` names, and adds an `Origin` fallback for a browser that sends no `Sec-Fetch-Site`: another origin of `OAUTH_FRONTEND_URL`'s site is refused the cookie the same way. Prod field test 17/17: a VALID token under the plain name answers 401, no plain name is set by sign-in, the OAuth start or sign-out, and with no `Sec-Fetch-Site` a sibling `Origin` answers 401 while the app's own answers 200 |
| P0a-3 `/ws/tasks` first-message auth | done 2026-10-20 | #158 (closes #154) |
| P0a-4 idempotent hot path, crash-safe | done 2026-10-21 | #160 (POS), #161 (invoicing); closes #155 |
| P0a-5 one УНП counter per fiscal device | done 2026-10-21 | #163 (closes #156). ⚠ After deploying it, run `bun run migrate` once (or set `MIGRATIONS_AUTO=true`): until then a fiscal sale on a device with history is refused, not mis-numbered |
| P0a-6 schedulers independent; tasks owned | done 2026-10-21 | #166 |
| P0a-7 timeouts on every outbound call | done 2026-10-21 | #165 |
| P0b-1 node role; refuse committed example secrets | done 2026-10-21 | #164 (closes #157). `pdf.chromePath` lands with P0a-2 |
| P0b-2 home registry, route gate, write guard | done 2026-10-21 | #167, #169. The read-only request context moved to P0b-4 (it needs P0b-4's list of GETs that write; see #169 for the Bun `AsyncLocalStorage` findings) |
| P0b-3 cross-org writers, sweeps, migrations | done 2026-10-21 | #170. `homeScope()`; joining an org homed elsewhere (invite, registration, OAuth, desktop enrollment) is refused |
| P0b-4 reads that write | done 2026-10-21 | #172. The read-only request context; `GET_WRITERS` lists the companion-number print, the App Hub and the OAuth callback. At home an unlisted one is warned about, not refused |
| P0b-5 schedulers gated by home | done 2026-10-21 | #173. Digest, backup, desktop reaper, and the orphaned-task sweep; `homeScope(field)` |
| P0b-6 scripts refuse to write elsewhere | done 2026-10-21 | #174. `scripts/lib/home-guard.ts`; `backfill-movement-reference` now requires `--org` |
| P0b-7 versioned migrations runner | done 2026-10-21 | #162. Global still runs `bun run migrate` by hand (`MIGRATIONS_AUTO=false`) |
| P0b-8 relative file paths | done 2026-10-23 | #177 (release N): readers take either form (`resolveStored`), `File.sha256` + migration `0002`. #182 (release N+1, closes #180): writers store the relative form, and migration `0003` rewrote the rows. Prod after `0003`: 2996 `DocFile` and 2973 local `File` rows, none absolute, every document's bytes present; the 167 `File` rows the Files app had left pointing into the inbox now point at their document; 127 rows with no bytes and no document are listed, not deleted (removing them is the owner's call). After `0003`, roll back no further than `v20261023-f8afae854508`, the first release whose readers take the relative form (#177) |
| P0b-9 reproducible, allow-listed build | mostly done 2026-10-24 | #176: `.dockerignore` (S-10). #191: Bun 1.4.4 pinned, `bun.lock` committed, `--frozen-lockfile`. #192 + lgr-deploy 07b5de3: uid 1000, read-only root filesystem. **#195 (deployed `v20261024-58e8caced910`): `bun run build:server` → `dist/lgr-server/`** (manifest with every sha256, `app/server.js`, `app/migrate.js`, four vetted scripts, the 8 SPAs under `ui/`, served with `LGR_UI_ROOT`), and `bun run check:package` (AC 21, 66, 67: unlisted or changed files, ignored paths, secret files and names, other origins in a built SPA, scripts whose import graph touches an issued document, NODE_ENV inlined). CI builds, checks, boots and rebuilds it (identical manifest). Booting the bundle found five defects: `Bun.build` inlines `process.env.NODE_ENV` as "development", so the production guards compiled out; the PDF stylesheets and logo were read from beside the source; the migration checksum was `up.toString()`, which a bundle prints differently (now the file fingerprint, `fingerprints.json`; prod re-recorded its 6 records on 2026-10-24); the portal served purestat.ai's analytics from every build (now added by the server on `global` only, like swagger); the static plugins were unawaited, so assets 404'd for ~180 ms after ready. Spike: `--compile --target=bun-windows-x64-baseline` (127 MB) boots and prints an invoice. The Chrome is done: #215 (merged; nothing to deploy on lgrai.app; CI's package boot prints with the Linux build, whose digest, computed on Windows, matched on Linux: `chrome-headless-shell` at puppeteer's pinned build, tree-pinned by `packages/server/pdf-browser.lock.json`, in `<home>/chrome/`, handed to the API by `lgr-server`; never the machine's Edge or Chrome, which relaunches itself with an update pending and leaks headless browsers; end to end on Windows 14/14). Open: the fonts and libraries a Linux master needs (P1-7's packages), the Dockerfile running the package (P0b-9b), the Linux `--compile` run |
| P0b-10 bundles exclude FR-20 state | done 2026-10-21 | #175. `db/home/node-state.ts` (`OrgHome`, `BackgroundTask`); a restore skips such a section from an older bundle |
| P0b-11 docs | done 2026-10-21 | #179: the model count (71), `desktop.md` and `overview.md` as built, the SUPTO producer appendix, the new `docs/architecture/nodes.md`, and CLAUDE.md's package and script lists |
| T-0 the field lanes, first run | done 2026-10-27 | lgr-deploy #29 (`vmtest/`). `lib/host.sh` reconciled with roomler's orchestrator: from mars, guests are overlays of roomler's goldens on zeus (`win11`, `ubuntu-gui-noble`, `ubuntu-docker-noble`) on `vmtest-net`, reached over SSH through the host, live only with `LGR_VMTEST_LIVE=1`, with rails (one LGR guest per host, jupiter only in a window, no live roomler run, `vmtest-audit`). The Win11 per-user cell logs a STANDARD user (`lgrdesk`) on at the console and runs the driver there as a `/IT` task; the per-machine cell gives the golden's admin autologon; the driver asks the host for `cut`/`presence`/`revoke`. Node and playwright-core cached and checksum-verified on mars; releases fetched by tag; the synthetic prod org `lgr-fieldtest` (admin vmtest@lgr.invalid; one-time codes per guest, revoked at the end). `win11` nsis/user 8 PASS (install, Authenticode G ROX LTD timestamped, local storage, register on production with an 8 h skew, no-ipc, desktop-walk, print); msi/admin install, signature, local storage, desktop-walk; `ubuntu` deb/user install + GPG; the window cells NA there (WebKitGTK has no CDP). About 20 harness defects fixed with fail-first evidence (in its commits). Product findings, all fixed 2026-10-28: the hub called a cut desktop online for 4 min and never sent the revoke notice (#332); with #332 deployed, a 0.1.6 shell heartbeated only when its blocking read returned (lastSeenAt 51 → 91 s), so the hub now sends a `desktop:tick` every 15 s (#339, after it ≤35 s); the shell ignored the heartbeat ack, learned the start path only at enrollment and could not redeem an ephemeral enrollment key (#328 → #340, **desktop-v0.1.7**: lane-gated on the signed draft, red on 0.1.6 and green on 0.1.7 for each, `ephemeral-cleanup` PASS on a guest shutdown; published and offered to the fleet, lgr-deploy ec4ed81; FR-14 field-log entry #342). msi/admin's CDP blocker was version-independent (#341): WebView2 Runtime 150+ ignores every `WEBVIEW2_*` environment override in an ELEVATED host, and the admin cell ran the app from a `/RL HIGHEST` task. lgr-deploy#32 starts it de-elevated, as its user does; on 0.1.7 the cell then passed every check, and with an ephemeral key `ephemeral-cleanup` too. The same cause had kept CI's Windows CDP smoke dispatch-only for three weeks (#116): the runner is elevated, so #352 opens the port through the HKLM `AdditionalBrowserArguments` policy instead (first green walk on the runner, 14 passed) |
| T-1 two-node harness | done 2026-10-24 | #196. `packages/tests/src/two-node/`: a global and a master, each on its own replica set; a TLS front with a CA `openssl` mints for each run (no key is committed); a chaos proxy on raw TCP (`drop`, `blackhole`, `down`/`up`, `delay`, `throttle`, `flapAt`). CI's **Two nodes** step runs it against the package (`LGR_TWO_NODE=1`). It proves AC 66 across two nodes, that each node keeps its own data, TLS with the run's CA, and an uplink that blackholes, is cut and comes back; the protocol cells join as P1/P2 land. Two traps: WebSocket close codes 1005/1006/1015 are only ever reported, and passing one to `close()` throws (`sendable()`); lifting a blackhole must close the connections that went silent |
| T-2 synthetic field-test org, data-scan | done 2026-10-24 | #197. `scripts/seed-fieldtest.ts`, only for `lgr-fieldtest[-<name>]`, deterministic per seed: `small` (300 products) in ~11 s; `regal` (23,000 products, 900 movements, 1,500 files) in 7 m 48 s against the package. Every ЕИК has a wrong check digit and every address is under `.invalid`. `scripts/data-scan.ts` (AC 45): `--export` lists the real orgs' ids and slugs from production through the native driver, `--denylist` refuses a throwaway that holds any of them. ⚠ The demo seed reuses a real customer's slug (`regal`): never run it on a throwaway |
| T-3 master lanes and the machine floor | in progress 2026-10-28 | lgr-deploy #30 (`vmtest/`), gjovanov/lgr #333 (server-v0.1.1) and #338 (server-v0.1.2), both prereleases. Master lanes `master-win11` (msi) and `master-ubuntu` (deb), airgapped: install, signature, service, status, the setup console, `lan-closed` and `mongod-private` asked FROM THE HOST, `service-boot` after `virsh reboot` with nobody signed in. Machine shapes (`_shape`): `-4gb`, `-2gb`, and `-noavx` (the host CPU with the AVX family off in CPUID; Windows 11 hung on QEMU's Westmere); `refused` lanes run the catalogue's `preflight` (AC 14) and `nothing-installed`. An unreleased build runs from its PR artifacts (`LGR_VMTEST_SERVER_ARTIFACT`). Five product defects, each hidden by CI's runner, which has the VC++ redistributable, 16 GB and AVX: (1) 0.1.0's MSI failed with 1603 on a clean Win11 (`lgr-server.exe` linked VCRUNTIME140); (2) the service then refused every start, because the preflight looked for the runtime in System32 only while the package carries it in `versions\<v>\bin` (both #333); (3) the 4 GB floor refused every 4 GB machine (a 4096 MB guest reads 3.8 GB on Linux, just under 4 GiB on Windows); (4) the supervisor refused to start on any failed check, so a master whose disk fell under 20 GB free would stop at its next reboot; (5) AC 14 had never been implemented: both installers installed on a no-AVX or 2 GB machine (3–5 in #338: an immediate MSI DLL custom action `src/msi.rs` and a .deb `preinst`, first install only; `MIN_USABLE_RAM` 3.25 GiB; `blocks_start`; and refusals that read true in the event log). Signed server-v0.1.1: `master-win11` 8/8 and `master-ubuntu` 8/8. Signed server-v0.1.2: all eight lanes, 40/40: `master-win11`, `master-ubuntu` and both `-4gb` 8/8 each; both `-noavx` and both `-2gb` refused with the reason (msiexec 1603 with it in the log; apt quotes the preinst) and nothing installed. Left in T-3: Win10 and the `compose`/`k8s` methods (no golden, no Compose bundle yet), `soak`, the LAN verbs, `power-pull`, `snapshot-revert`, `clone`, and the e2e `master` project |
| T-3 power-pull and the LAN ingress | done 2026-10-28 (lanes) | lgr-deploy#34. Four more checks on every airgapped master lane. `power-pull` (AC 13): the guest registers a probe org THROUGH THE SETUP CONSOLE (token → session cookie → `POST /api/auth/register`), the host `virsh destroy`s at once, and after the boot the server must be up as the same node with the write there: the probe person's sign-in answers `not_activated`, which only a present org, membership and person can (checked before the pull too). Nothing about the probe touches the guest disk (a synced file would flush mongod with it). Then the LAN ingress, opened the only way there is (`LAN_INGRESS=on` in `config/api.env` and a restart), asked FROM THE HOST (`lib/lan-probe.sh`): `lan-auth` (AC 15: health 200, 401 `desktop_required` with no and with a forged desktop token, mongod closed), `ingress-control` (AC 47: `/internal` and `/api/setup` 404, a register the client stamped `console` 404, a foreign Host 403, the console closed to the LAN) and `lan-tls` (the leaf chains to the CA at `/__lgr/ca.pem` and names the address). Signed server-v0.1.2: `master-ubuntu` 12/12, `master-win11` 12/12. Found: **#350**, a master's setup never completes (nothing writes `state/setup-complete`), there is no setup flow (LAN access, registration and the backup destination are config and CLI), and an Air-gapped master's first admin can never sign in (`register()` leaves them inactive until an emailed link, and there is no mail path): owner decision. And a hardening the cut cannot hit on demand: **#353**, every supervisor state file is now flushed before its rename and its directory after (a cut seconds after a first start could leave an empty `node.json`, exit 7 for good), with server 0.1.3 |
| T-3 clone, the backup drive, server-v0.1.3 | done 2026-10-28 (lanes) | lgr-deploy#35, gjovanov/lgr #353 + #355, `server-v0.1.3` (tag on d4f95255, a prerelease). `clone` (AC 50): an Ubuntu master shut down, its disk COPIED into a second guest with its own MAC and cloud-init instance, both on one network; each recorded the other in `state/clone.json` within 83 s, found by the DNS-SD advert and proven by a TLS handshake against its own LAN CA (P3-7e had only run in-process). NA on Windows (UEFI vars and TPM belong to the domain). Found **#356**: a copy keeps `/etc/machine-id`, so networkd sends the same DHCP client id and dnsmasq gave BOTH machines one address, which the LAN check ignores by design (its own stale advert looks the same); only lgrai.app sees that clone (proposal: RFC 5227 address-conflict detection). The backup drive (AC 20): `backup-local` (a hot-plugged USB drive as `BACKUP_LOCAL_PATH`, `lgr-server backup now` lands the bundle on it), `backup-unplugged` (pulled out and restarted: nothing lands), `backup-own-disk` (a service-writable folder on the system disk). Found **#355**: the local copy took ANY existing folder, so one on the system disk got every copy beside the database, read back fine and said `reached`; on a master a location on the data's own disk (`stat().dev`) is now a failed destination (red on 0.1.3 PR packages, green with #355, both OSes). Also **#353**: every supervisor state file is flushed before its rename and its directory after (a cut seconds after a first start could leave an empty `node.json`, exit 7 for good). The signed, unpublished 0.1.3 build (dispatch 40773076294) passed `master-ubuntu` 16/16 and `master-win11` 15/15 before the tag |
| T-3 the updater by hand, server-v0.1.3 and server-v0.1.4 signed | done 2026-10-29 (lanes) | Signed `server-v0.1.3`: all eight master lanes 70/70 (15/15 Windows, 16/16 Ubuntu, both -4gb; the four refused lanes 2/2). New lgr-deploy cells (`feat/vmtest-update`), FR-20.20 the air-gapped way (AC 19, AC 59): N-1 installed and a probe org registered, then `lgr-server update apply` with the release's bundle and signatures. `update`: N's bundle refused under N-1's `.sig` (and `.asc`), switched to after a backup, confirmed by the helper after five clean minutes, N-1's bundle refused as a downgrade without a restart. `rollback`: N killed until the helper goes back to N-1 from disk, N refused afterwards. `restarts`: three orderly restarts during the watch must not count. On signed 0.1.2 to 0.1.3: update 5/5 and rollback 4/4 on both OSes (back from disk in 226 s and 125 s), restarts red on both. Found **#369** (merged 04268292, server 0.1.4): on Ubuntu, unattended-upgrades' needrestart restarted the master three times in 90 s, and the helper, which counted any new process as a crash, took a good 0.1.3 back and never switched to it again; it now counts crashes only (systemd `NRestarts`; on Windows a process seen STOPPED with an error, which the SCM's recovery holds for at least 5 s). **#370**: whether needrestart should restart a master at all (a decision). The fix guards the first update after 0.1.4 is the last known good version: the helper runs the last version known to work. A test-only signed 0.1.5 over 0.1.4 (built, lane-tested, deleted from GitHub) proved it: `restarts` green on both OSes. Its rollback lane found **#372** (merged c98d9522, also 0.1.4): the helper stopped a version one second into its boot-time migrations, the lock (10-min TTL) stayed held, and the version it went back to waited ten minutes alive and not serving, while the helper reported "the previous version runs". Now a lock whose holder is a dead process on this host is taken over at once (`holderIsGone`), and "clean" is the API serving by its own account (`api.ok`, `api.uptimeSecs`), never its process. `server-v0.1.4` (tag on c98d9522, a prerelease as `server-release.yml` makes every server release for now): its signed dispatch passed the eight master lanes 70/70 and update and rollback from 0.1.3 before the tag, and the PUBLISHED release passed again, 106/106: the matrix 70/70, then `update` and `rollback` from `server-v0.1.3` 9/9 each on both OSes (confirmed within 240 s and 301 s, back from disk in 226 s and 125 s). `restarts` is red from any N-1 older than 0.1.4, by design: the helper that watches N is N-1's |
| T-3 setup, the night restart, the ARP watch and the image, server-v0.1.5 | done 2026-10-30 (lanes) | goran's four decisions of 2026-10-29, in one release. **#373** (#370): the .deb's needrestart conffile, and the supervisor restarts itself in place at night when a library it maps was replaced (`night_restart.rs`, `REEXEC`, same PID). **#374** (#356): RFC 5227 ARP conflict detection, Linux only, on a `cap_net_raw=p` FILE capability the root install writes onto the binary. **#376** (#350, FR-20.17/18): setup on the console (link level, the org with its founder ACTIVE, LAN and backup applied by a restart in place, the first till, finish), `setup reset`. **#375** (#367, option A): the .deb's home in an image, `network_mode: host`/`hostNetwork`, one volume, the machine check reading the container (cgroup memory limit, overlayfs refused), `update apply` refusing in a container, and the release carrying the image as a `.tar.zst` with its compose and k8s files, pushed to GHCR. New lane checks (lgr-deploy#37): `setup-flow`, `setup-reset`, `night-restart` (Ubuntu), `address-check` (Ubuntu). The first #376 lane run found that a restart in place left every connection its ingresses had accepted served by the OLD round, so a client that keeps its connection alive (PowerShell, a browser on the setup page) never saw the settings applied (fixed in 89a9d9fc; the Ubuntu lane now polls over one kept-alive connection, which curl never did). The image job showed the ARP watch ON in a container, under Docker's default capabilities. `server-v0.1.5` (tag on 96f05110, a prerelease, with its image public on GHCR as `ghcr.io/gjovanov/lgr-server`, like the repository): its signed dispatch (40925662096) passed before the tag, `master-win11` 17/17 (NA: `address-check`, `night-restart` and `clone`, Linux's), `master-ubuntu` 20/20, both `-4gb` the same, the four refused lanes 2/2, and from `server-v0.1.4` `update` 5/5 and `rollback` 4/4 on both OSes (confirmed within 265 s and 301 s, back from disk in 226 s and 125 s), and `restarts` 3/3 on both: 0.1.4's helper counts crashes only (#369), so three orderly restarts during its watch did not stop 0.1.5 being confirmed (507 s and 352 s after the first); 14 lanes, 106 PASS, 0 FAIL. The image lanes on that build (lgr-deploy#38): `master-ubuntu-compose` 19 PASS, 1 FAIL, 1 NA and `master-ubuntu-k3s` 20 PASS, 1 NA (`night-restart`: nothing replaces a library inside a running container), the .deb 21/21 on the same harness; `mongod-private` asks 27118 now. Compose's one FAIL was the new `clone-same-address` check (lgr-deploy#39) reading the driver's trailer instead of its JSON, fixed before the merge; both copies had recorded each other. The PUBLISHED release, from its own assets on lgr-deploy master (0828282): `master-win11` 17 PASS, 4 NA (`clone-same-address` joins the three), its `mongod-private` asking mongod's real port, 27118, for the first time on Windows (the dispatch's Windows lanes predate lgr-deploy#38); `master-ubuntu` 21/21 (`clone-same-address` in 53 s, `probableClone` false on both copies); `master-ubuntu-compose` and `master-ubuntu-k3s` 20 PASS, 1 NA each (`clone-same-address` in 78 s and 77 s), each loading the release's `.tar.zst` with no pull, whose manifest (`sha256:2569d89c…`) is the one GHCR serves anonymously as `0.1.5`; both `-4gb` like their OS; the four refused lanes 2/2; and from `server-v0.1.4` `update` 5/5 on Windows (confirmed within 301 s), `rollback` 4/4 on both (back from disk in 225 s and 125 s) and `restarts` 3/3 on both (confirmed 508 s and 357 s after the first). Its first `master-ubuntu-update` was 0/5 and tested nothing: the install of 0.1.4 lost dpkg's lock to unattended-upgrades ("It is held by process 1995 (unattended-upgr)"). The harness had looked at the lock a moment before and seen it free, because unattended-upgrades takes it only to unpack. lgr-deploy#41 (2acf8fc) waits for apt to go idle and has every install wait on that lock (`DPkg::Lock::Timeout`), and the lane re-run on it passed 5/5 (`apt-ready` waited 49 s, and 0.1.5 was confirmed within 241 s); 16 lanes, 148 PASS, 0 FAIL, 10 NA. Found: **#380**, `probableClone` is never true for a copy at the original's own address on Linux. The other copy's IP packets carry a local source and are dropped as martians (`accept_local=0`), so its DNS-SD advert never arrives; ARP is read on a packet socket, which is why both copies still record the conflict, within 52 s on the .deb and 78 s on k3s (reproduced in two network namespaces on one veth pair). And an update gap: the `cap_net_raw` file capability is written by the code that installs a version (`update install-bundle`, which the .deb's postinst runs from the NEW package, `update apply`, the helper's own download, `service install`), and 0.1.4's code predates it. So 0.1.5 installed by 0.1.4 (`update apply` by hand, as the lanes do, or 0.1.4's helper) carries none and runs with the ARP watch off, saying "the next install or update gives it one"; a .deb upgrade runs 0.1.5's own postinst, so by the code it is not affected (no lane upgrades through apt). lgr-deploy#40 makes the update cells print it (`LGRTEST-INFO address-state`). On the published release `restarts` read `capability none, watch off`, and `update` read `capability cap_net_raw=p, watch off`: its repair step had applied the same bundle again with 0.1.5's own `update apply`, which gives a version installed already its capability (`Installed::Already`, exit 0, no restart), while the process, started before, keeps the watch off until its next start, which the lane does not reach. Owner decisions: whether that mend stays an operator's step (the same bundle again, then a restart) or 0.1.5 makes it itself (#374's fork); #380's fix (read the other copy's advert on the packet socket, drop the advert look, or correct the docs), and with it whether a probable clone locks numbering; whether a conflict is reported to lgrai.app (`sanitizeHealth` drops it today); and an alarm for a night restart that open tills keep deferring (#373 has none) |
| T-3 goran's decisions of 2026-10-30, server-v0.1.6 | done 2026-10-30 (lanes) | The four questions the 0.1.5 release lanes left (the row above), decided as recommended, in gjovanov/lgr#382 (merged f2faa11b). **#380**: a copy at this server's own address is a probable clone again. Its mDNS comes from this machine's own address and the kernel drops it as a martian, so `arp.rs` reads it on a second packet socket (IPv4 UDP to 5353, a classic BPF filter attached before the bind; `mdns_wire.rs` parses it, every length bounded). An advert is kept only from the MAC that claims the address over ARP. A new conflict makes the advert announce again (mdns-sd's re-register), because a copy never hears a query from here: the martian rule works both ways. Still no lock: a probable clone is reported, and only the TLS proof locks numbering (both copies see each other, so a lock would stop both). **#373's alarm**: seven nights kept out by open tills (the update gate's count, `Decision::Busy`) raise `blockedNights`/`alarm` in the status, a WARN and the CLI's ALARM. **Reporting**: both ride in the health frame (`address`, `nightRestart`). lgrai.app keeps them bounded, raises `address_conflict` (detail `probable_clone`) while the conflict was seen in the last 15 minutes, and shows the restart alarm on the Servers and Nodes rows. The master's own status page shows both, which is all an air-gapped server has. **The 0.1.5 gap** needs no code: only 0.1.4's code leaves it, and the next update closes it. The server-v0.1.5 release notes and `server-install.md` say how to mend it now: the same bundle again with 0.1.5's `update apply`, then a restart. Never `service install`, which rewrites the unit past `current`. Proven before the merge in a privileged container on mars: clippy, 251 unit tests, and 7 root-only veth tests, one of them a copy in another namespace at the SAME address running mdns-sd's real responder. That test's first run failed only because a fresh namespace's `lo` is down, and mdns-sd will not start without it. lgrai.app deployed as `v20261030-c099ebacf733`; the prod image, probed in a throwaway container, keeps the fields and raises the alarm. lgr-deploy#41 (the dpkg-lock race), #42 (`clone-same-address` asserts `probableClone` on both copies from 0.1.6). The signed dispatch of 0.1.6 (41004074162) on harness c9b297c: `master-ubuntu` 21/21; `master-ubuntu-compose` and `-k3s` 20 PASS, 1 NA each; `clone-same-address` had `probableClone` on BOTH copies within 52 s, 78 s and 78 s (false on both every time on 0.1.5). `master-win11` 17 PASS, 4 NA. From `server-v0.1.5`: `update` 5/5 on both OSes (confirmed within 240 s and 301 s), and `address-state` reads `capability cap_net_raw=p, watch on`, so 0.1.5's own install gives 0.1.6 its capability and the gap does not recur; `rollback` 4/4 on both (back from disk in 225 s and 125 s); `restarts` 3/3 on both (confirmed 508 s and 358 s after the first). 10 lanes, 102 PASS, 0 FAIL, 6 NA, all green on the first run. `server-v0.1.6` is tagged on f2faa11b and published as a prerelease (tag build 41037018820, every job green). The PUBLISHED release, from its own assets (each sha256 checked against the release's) on lgr-deploy master (c9b297c): `master-win11` 17 PASS, 4 NA (`address-check`, `night-restart`, `clone` and `clone-same-address`, Linux's); `master-ubuntu` 21/21 (`clone` within 82 s, `clone-same-address` with `probableClone` on both copies within 53 s, `address-check` `cap_net_raw=p` and the watch on); `master-ubuntu-compose` and `master-ubuntu-k3s` 20 PASS, 1 NA each (`night-restart`; `clone-same-address` with `probableClone` on both within 78 s each), each loading the release's `.tar.zst` with no pull (`--pull never`, and k3s's images folder on v1.36.5+k3s1), whose manifest (`sha256:4e9155a4…`) is the one GHCR serves anonymously as `0.1.6`; both `-4gb` like their OS; the four refused lanes 2/2; and from `server-v0.1.5` `update` 5/5 on both (applied in 19 s and 4 s after a backup, confirmed within 265 s and 301 s; `apt-ready` waited 49 s, on its first try), `rollback` 4/4 on both (back from disk in 225 s and 125 s) and `restarts` 3/3 on both (confirmed 508 s and 352 s after the first). On Ubuntu, `address-state` read `capability cap_net_raw=p, watch on` after `update`, after `rollback` (0.1.5 again) and after `restarts`: the 0.1.5 gap did not recur on the published release either. 16 lanes, 148 PASS, 0 FAIL, 10 NA, every lane green on the first run |
| T-3 the shop lane: a master and a till on one LAN | in progress 2026-10-30 | lgr-deploy#43 (merged 06438cd), gjovanov/lgr#384 fixed by #385 (merged 654afeda). The first lane with a TILL beside its master: `shop-ubuntu` (airgapped, this plan's `shop-standalone`). Two guests on one vmtest-net (14 GB, `vmtest-audit 14336 80`): the Ubuntu master installed from its `.deb` as a master lane's is, then set up on its console as a shop owner would (`shop-setup`: Air-gapped, the founder active, the LAN opened by a restart in place, the first till's pairing code, finished), and a Win11 till with LGR Desktop's per-machine MSI (`till-install`). The till installs FIRST: a pairing code lives 10 minutes, and a Win11 guest takes about as long to reach its console. Then, through the window over CDP: `discover` (AC 16: the onboarding lists the master by its DNS-SD advert, found through Windows' own DNS-SD within 6 s), `pair` (AC 16, FR-20.29: chosen from that list, its six words are the ones its code carried; the code is redeemed and the CA they name pinned), `master-app` (FR-20.32: Open LGR shows the master's app through the loopback proxy and its founder signs in), `proxy` (FR-20.32: `launch_required` with no launch secret, `host_refused` for another Host, `origin_refused` from another Origin; as the window the master answers as its API, never `desktop_required`; the port closed at the till's LAN address, asked from the HOST), `unreachable` (AC 17, FR-20.33: the master stopped, the page names it, the receipt-book line after 125 s, and the window back by itself once the master is), `pin-forged` (AC 16: the master stopped and an impostor at its address, with a certificate of its own under the real leaf's name; the till shows the unreachable page, and the impostor's own log counts 19 refused handshakes, `certificate unknown`, and no request). What only the host can do, the till asks for (`C:\vmtest\host-request` → `host_request_hook` → `host-done`). Nothing touches production. On the published `server-v0.1.6` and `desktop-v0.1.7` (shop2, harness 76800ea): 12 PASS, 1 FAIL in 15 minutes. The FAIL is **#384**: on a master, the portal's guard sent the signed-out window to `/landing`, lgrai.app's marketing page (Pricing, "Get Started Free"), with no sign-in form, the first screen a till showed of its own server. **#385** fixes it: a master's portal shell carries `<meta name="lgr-node" content="master">` (`portalShellFor`, beside AC 66's analytics tag), and the router sends a signed-out visitor to `auth.login` and redirects `/landing` there; lgrai.app is untouched. It turns the lane green with the next server release. shop1 found the harness's own trap: closing lgr-web's page over CDP leaves the shell holding the window, so Open LGR only raised it and logged nothing; the till restarts the app first, as `driver.ps1`'s `unreachable` does. Left in the shop lane: `bridge-lan` (a virtual serial pair and the simulator), `wan-cut-day`, `cable-pull`, `crash-mid-print`, a Windows master (`shop-win11`) (`rediscover`: the row below); left in T-3: Win10, `soak`, `snapshot-revert`, the LAN verbs, the e2e `master` project |
| T-3 the shop lane's `rediscover`: the master moved to another address | done 2026-10-30 (lanes) | lgr-deploy#44 (merged f565e3a). AC 16, FR-20.28: a paired till must find its master again after the master's DHCP lease moves while it runs. It finds it by the CA it pinned, an address that pin proves and never one the advert alone names, and its settings, pin, open window and session must follow. The host reserves the master's MAC a free address above vmtest-net's dynamic range (`virsh net-update … --live`: nobody else's, lifted when the guest goes, or by the next run after a killed one) and the master starts its DHCP client again (`networkctl reconfigure`, from a transient unit). The master's driver reads, in the server's own log (`<data>/logs/lgr-server.log`: the service never logs to the journal), when the certificate was re-issued and the advert moved. It then asks the new address for health, a certificate naming it, and the address `state/lan.json` gives new pairing codes. The till must log `the master moved from <old> to <new>`, its status must name the new address with the same pin, and the window must still answer as the founder through the proxy, live and after the app is restarted. On the published `server-v0.1.6` and `desktop-v0.1.7`: rd2 (harness d3eb562) 13 PASS, 1 FAIL (`master-app`, #384, as in shop2). `rediscover` PASS: the server re-issued its certificate and moved its advert 85 s after the renew (its 60 s rounds), and the till found the master at its new address 233 s after the move was asked (235 s in rd1). Most of that is presence: three attempts against the old address before the first look, each about 80 s, because the token mint to a dead address runs to its timeout; the look itself found the master at once. FR-20.28 and AC 16 set no bound, so this is a measurement, but a till cannot sell for those four minutes. rd1 had passed the till's half too; its master-side half asked the journal and wrongly said the server had not followed. Found on the way, in the field rather than the product: dnsmasq refuses the renewal of an address that is no longer reserved with a BROADCAST NAK, and systemd-networkd's client, renewing on a socket bound to that address, never hears it and moves only at T2 (the NAK is in zeus's log, with no DISCOVER after). So an Ubuntu master whose router changes its reservation keeps the old address until then. Left in the shop lane: `bridge-lan` (a virtual serial pair and the simulator), `wan-cut-day`, `cable-pull`, `crash-mid-print`, a Windows master (`shop-win11`) |
| T-3 server-v0.1.7, and the control socket's cut | done 2026-11-01 (lanes) | `server-v0.1.7` is 0.1.6 plus #385 and nothing else, at goran's word: tag on faac0002 (`release/server-0.1.7`, the version bump on 654afeda), a prerelease. Master's other PRs since 0.1.6 wait for 0.1.8. Its signed dispatch (41233799424) before the tag: `shop-ubuntu` 14/14 with `desktop-v0.1.7`, so `master-app` is green and #384 is closed in the field. The 16 master lanes first ran red from `master-ubuntu-k3s` on, none of it the build: a Roomler lab guest took the lane's address, because every overlay of one golden keeps its machine-id and so sends one DHCP client id, and the orphan that left refused the lanes after it. lgr-deploy#45 (777171b) gives the lanes' twins a static address, so a copy's own DHCP path is no longer exercised. Re-run on that harness: 148 PASS, 0 FAIL, 10 NA. `clone-same-address` on the static twin: `probableClone` on both copies within 54 s on `-4gb` and 48 s on k3s. The tag's build (41263241960): every job green. ⚠ That workflow predates #383's adoption, so the tag REBUILT: the published .deb's sha256 differs from the dispatch's, and the pass below is what proves those bytes. The release, from fresh downloads on mars: 24 assets, named as 0.1.6's; 7 of 7 sha256; 7 of 7 `.asc` in a clean keyring holding only roomler's published key; build provenance on the four packages; the bundle's HOME.json says 0.1.7 at faac0002, SUPTO 1; GHCR answers anonymously for `0.1.7` with `sha256:5fd40ae4…`. The PUBLISHED release, from its own assets on harness 777171b: `shop-ubuntu` 14/14 with `desktop-v0.1.7`; `master-win11` and `-4gb` 17 PASS, 4 NA; `master-ubuntu` and `-4gb` 21/21 (`probableClone` on both copies within 54 s and 53 s); `master-ubuntu-compose` and `-k3s` 20 PASS, 1 NA each (48 s each); the four refused lanes 2/2; and from `server-v0.1.6` `update` 5/5 on both (applied in 18 s and 5 s after a backup, confirmed within 266 s and 301 s; on Ubuntu `capability cap_net_raw=p, watch on`), `rollback` 4/4 on both (back from disk in 225 s and 125 s) and `restarts` 3/3 on both (confirmed 507 s and 365 s after the first). 16 lanes, 148 PASS, 0 FAIL, 10 NA, each of the 158 checks the verdict it had on 0.1.6. It was not green on the first run, three times. The shop lane's first try was 0 of 14 in 69 s with no guest booted: `vmtest-audit` counts a lane's own reservation on top of what it is asked for (the hook skips a lane's own, the audit cannot tell whose it is), so at 95 GiB allocated the gate said yes and the rails no. `zeus-room.sh`, `run-lanes.sh` and `shop-lane.sh` on mars now ask what the rails ask: shop 22, twin lanes 14, `-4gb` 12, others 8, strictly under 116 (the audit's budget is 118783 MiB, a MiB short of 116 GiB). `master-win11` then went 0 of 17 in 6 s: zeus's hook refused the boot, holding the just-stopped shop guests' room for its 120 s while a Roomler guest started in the same second. A gate cannot see that coming, so the runner takes such a lane again (`refused()`). The third is a real defect, **#418**. `master-ubuntu` 20 of 21: `backup-unplugged`, on the first backup after a reboot, `the control socket's answer has no end of headers`, the only time in about 50 runs of that check. `server.timeout()` lifts Bun's 10 s idle limit over TCP and does nothing on a unix socket (measured on the Bun in the published packages, Linux and Windows, one variant per process), so since P1-8d every control-socket answer over about 12 s was cut with an empty EOF. No backup, no switch: a master whose backup takes longer never changes version, and a mirror page or a file's first chunk is cut the same way. In every server release, 0.1.0 to 0.1.7, so not 0.1.7's regression. That this lane's backup crossed the limit is inferred: the guest was gone before its API log could be read. **#419** (merged b1c431b8, fix ad516805) sets `idleTimeout: 0` on that socket and removes the three calls that did nothing; its test holds each route 13 s through a client that reads as `control.rs` does, red before and green after, and it goes out with 0.1.8. With mongod stopped first, so that `POST /backup` blocks for the hold, on signed images in a container: the old 0.1.8 build fails with that error at 15 s, the fixed one answers at 15 s and 40 s; those containers held no org, so that proves a held request is answered, not that a bundle lands after a stall. Same bytes again: `master-ubuntu` 21/21. ⚠ The OLD version's API takes the backup before a switch, so a master on 0.1.7 or older that is hitting this cannot leave by itself: `lgr-server update install-bundle <bundle> --start --no-backup`, with a copy made first. The lanes' org is tiny, so they do not exercise a long backup; the master lanes have no check that would catch #418 coming back |
| T-3 server-v0.1.8 and desktop-v0.1.8, #453's version floor, and the lane check #418 lacked | done 2026-11-05 | **server-v0.1.8** is master at f31d1327 (2026-10-31: #386–#398, among them the till printer gate, the session report, the Eltrade device page and the month-end fiscal period) plus #419's fix cherry-picked (`release/server-0.1.8`, 00e54752). Its signed rehearsal (41270059845) passed the lanes on 11-01: `shop-ubuntu` 14/14 with desktop 0.1.8's draft, and all 16 master lanes green, `update`, `rollback` and `restarts` from 0.1.7 included. It was tagged on 00e54752 on 2026-11-05, and the tag's run adopted 41270059845 (*"Nothing is rebuilt"*). The 24 assets are byte-identical to the files the lanes ran. 7 of 7 `.asc` verify in a clean keyring holding only roomler's published key. The bundle's HOME.json says 0.1.8 at 00e54752, SUPTO 1. GHCR answers `0.1.8` anonymously with the archive's image (config `sha256:992d9834…`). ⚠ The registry re-serialises the OCI manifest as Docker v2, so compare config digests, never manifest digests. The superseded rehearsal of f31d1327 (41235764746) has no artifacts left, and `release/server-0.1.8` is gone. **#453's floor was false.** 311c3517 (11-04) set `FR23_MASTER_VERSION` to 0.1.8, but 0.1.8 predates FR-23 R1 (#416, `payment_receipt`) and R2 (#441, `payment_storno`): neither type appears in any file of the release. So lgrai.app would have moved or re-seeded an org with refunds onto a server that books a refund as a sale. #528 (merged 4e5b590b, on lgrai.app since v20261105-604a7b4c5e58) makes it 0.1.9, and moves master's own server to 0.1.9. A master reports its supervisor's Cargo version, and a build of master called itself 0.1.8 while the 0.1.8 that ships is other code. move.flow and reseed.flow now refuse 0.1.8 for such an org, fail-first. `NODE_MIN_MASTER_VERSION` stays: no `SERVER_RELEASE_VERSION` is offered, so raising it would leave masters outdated with nothing to update to. **desktop-v0.1.8** (0.1.7 plus #348) was published from its draft (*"Nothing to build"*, the 14 digests unchanged) and offered (lgr-deploy eaac280); FR-14's release log has it (#533). **The lane check #418 lacked** is lgr-deploy#55 (60ee068a; both mars runner checkouts are on it). `backup-held` freezes mongod (SIGSTOP; on Windows `NtSuspendProcess`, with SeDebugPrivilege turned on), asks `backup now`, and thaws it 20 s later. It wants the answer after the hold, with a new bundle. Fail-first on the published 0.1.7: `master-ubuntu` cut after 12 s and `master-win11` after 9 s, both with `no end of headers`. On 0.1.8's bytes it is answered after 35 s and 20 s, with a bundle each. The same runs found `night-restart` red on both Ubuntu runs, which 0.1.8 had passed on 11-01. The mongod the restart had just started mapped 25 (and 5) deleted libraries: unattended-upgrades was still at work in a fresh guest, whose packages are as old as the golden's bake. The check now quiets apt first, as the update cells do, and a failure names the libraries. Re-run on 0.1.8: `master-ubuntu` 22 PASS, 0 FAIL, 0 NA (`apt-quiet after 31 s`). #350, #356, #367, #370 and #380 are closed with their lane evidence. Left in T-3: Win10, `soak`, `snapshot-revert`, the LAN verbs, a Windows shop master, `bridge-lan`, `wan-cut-day`, `cable-pull`, `crash-mid-print`, and the e2e `master` project. A server release from master, FR-23 aware (0.1.9), is the next one through the lanes |
| T-3 the e2e `master` project | done 2026-11-06 | gjovanov/lgr#542 (merged d2455fcf). Playwright drives a real master, not lgrai.app: `packages/e2e/scripts/master-stack.ts` starts one the way the two-node tests do (`startNode`, the front's secret, the LAN address and its fingerprint, a status file beside the node token), founds its org through the setup console, pairs a stub desktop, and puts two fronts before it, `lan` on :4989 and `tunnel` on :4990. Four specs, 12 tests. Setup: nothing founds an org outside setup (FR-20.18), the setup and internal routes are never served over HTTP (AC 47), there is no default credential (FR-20.17), a signed-out visitor is asked to sign in instead of shown the landing page (#384), and the founder signs in with the password set in setup. Desktops: a pairing code names the LAN with its six words; the till paired at setup is listed and active. The till's PIN: the pad is offered on the LAN; three wrong PINs are free, the fourth slows the next try, and nothing ever locks; through the tunnel the pad is not offered and a PIN never signs in. Status: the supervisor fresh, the org homed here, Прил. 32 ready to copy; a supervisor that stopped writing its status is said to have. Three mutation runs, each caught by the spec that guards it. The nightly runs it as a step of its own (`--output=test-results-master`): its first run on CI passed 12 of 12. |
| T-3 the simulator's hold | done 2026-11-06 | gjovanov/lgr#545 (merged 2ae6bb75). The e2e Eltrade stub's `POST /fault {holdAt, holdMs}` keeps the device busy on the next `holdAt` command for `holdMs`, saying SYN every 60 ms as a printing device does, so `fiscal/isl-tcp.ts` and the shell's `framing.rs` keep waiting instead of ending the exchange at their 2.5 s first-byte limit. One-shot; a retransmit is answered at once as a replay; a new `/fault` or `/reset` ends a hold in progress; a hold the stub cannot honour is refused whole. `/state` shows the hold armed, the one in progress (`holding`) and how many ran (`held`, counted since the device was fresh). Six tests through the real `IslTcpTransport` (a 3 s hold on 4Ah answered after 3 s with about 50 SYN), five mutations each caught. It is what `cable-pull` and `crash-mid-print` stop a print with. |
| T-3 the simulator's clock | done 2026-11-06 | gjovanov/lgr#550 (merged 6968c16e). The e2e Eltrade stub's device clock now runs. It used to hold one instant, the time of its last reset, so twenty minutes into a lane it was twenty minutes behind, and a sync refused for the device's own drift would have passed for one refused for the master's clock. The stub now counts on a monotonic clock from when the device was last set, as an RTC does. It is deliberately not a distance from the machine's clock, because `clock-push` moves that clock three days ahead. A 3Dh sets the time, and `/state` gains `clock` and `clockSets`. 9 tests, 3 mutations each caught. Only the stub changed. |
| T-3 server-v0.1.9 | done 2026-11-06 | **server-v0.1.9** is master at 8f896d76 (2026-11-06). It adds FR-24's one SPA and fiscal requests routed between pods (#403–#420), FR-23's documents (#528), and the rest of #401–#535. Tagged on 8f896d76 and published from its lane-tested rehearsal, run 42255108257: the adopt step says "Nothing is rebuilt". It is a prerelease, `verify-v019.sh` fails=0: 24 assets byte-identical to what the lanes ran, 7/7 `.asc` in a clean keyring holding only roomler's key, HOME.json 0.1.9 at 8f896d76 and SUPTO 6, GHCR's 0.1.9 serving the archive's image (config a246babd4271), and build provenance on the 4 packages. Lanes, 16/16 green: `master-win11` 18/0/4, `master-ubuntu` 22/0/0, `-compose` 21/0/1, `-k3s` 21/0/1, `master-win11-4gb` 18/0/4, `master-ubuntu-4gb` 22/0/0, both `-noavx` and both `-2gb` refused 2/2, `-update` 5/0/0 ×2, `-rollback` 4/0/0 ×2, `-restarts` 3/0/0 ×2, and the shop lane 14/14. `release/server-0.1.9` deleted. |
| T-3 the shop's fiscal device on both masters, and `clock-push` | done 2026-11-07 (lanes) | lgr-deploy#56 (merged 1056695b), six commits. **`bridge-lan`** (AC 17, FR-14.26 on a master): lgr's e2e Eltrade stub bundled into one file and run inside the master guest on the package's bun. The till's COM1 is a QEMU chardev connected to it from the host, the till assigns the device to itself and restarts, and a card sale and the close's Z-report print on it through the master. **`cable-pull`** (AC 18): the device holds the close for 30 s (#545) and the host takes the till's link down for 45 s; the sale is asked again under its Idempotency-Key, and one sale and one receipt under its УНП must result. **`crash-mid-print`** (AC 57): the device holds 71h and the API is SIGKILLed; the retry prints the sale saved before the crash, once. **`shop-win11`**: the whole lane with a Windows 11 master. **`clock-push`** (AC 58, FR-20.22): the master's clock three days ahead, and two rounds of its 30 s sync with the device connected must set nothing, while a person's sync is asked first (409 `clock_unconfirmed`). Two fixes the first runs needed. bl1's till driver blocked for its whole 2700 s, so every node call now has a deadline, each driver step goes to `trace.log`, the restart path no longer touches WMI, and a driver that does not finish leaves its steps and processes in the log. bl2's till paired with the Win11 golden's clock about 8 h off, which Windows Time later corrected mid-lane, so `host_boot` now sets every Windows guest's clock from the host. Runs on 0.1.9 + desktop-v0.1.8: bl1 15/17 (the hang), sw1 15/18, bl2 16/18, sw2 15/18, bl3 17/18. In bl3 everything is green but `clock-push`, which is #559 from the master's side. Product defects found: **#555** (a master's fiscal request just after an API restart was forwarded to the dead process through the egress proxy and answered 501) → #557, deployed to lgrai.app as `v20261106-c6c66c4bf259`; **#556** (the Windows service never said STOP_PENDING, so `Restart-Service` left the server down) → #558; **#559** (a till whose clock, or whose master's clock, moves more than 4 h after pairing never mints a token again) → #561, which ships with the next desktop release. Also filed: #549 (an air-gapped master locks nothing after a restore from outside the app; for the owners). |
| T-3 server-v0.1.10 | done 2026-11-07 | **server-v0.1.10** is master at 35f5b9f2 (2026-11-06): 0.1.9 plus #537–#560. Its product changes are #541 (S-34: analysing a Files document takes the write permission of what it maps into, and a snapshot's diff takes what reading stock takes), #553 (the session report's VAT rows add up to its total, and the session's money goes only to those who may read it), #557 (#555: a fiscal row at this process's own address runs here) and #558 (#556: the Windows service says STOP_PENDING). #560 is the bump. It is the first two-digit patch, and `version.rs` and `compareVersions` both compare numerically. Tagged on 35f5b9f2 on 2026-11-07 and published from its lane-tested rehearsal, run 42310562028: the adopt step says "Nothing is rebuilt". It is a prerelease, and `verify-v019.sh` with `VER=0.1.10` gives fails=0: 24 assets byte-identical to what the lanes ran, 7/7 `.asc` in a clean keyring holding only roomler's key, HOME.json 0.1.10 at 35f5b9f2 and SUPTO 6, GHCR's 0.1.10 serving the archive's image (config e98d91089395), and build provenance on the 4 packages. Lanes (`~/lgr-vmtest/run-v0110.sh`, log `lanes-v0110.log`), all green. The shop lane went 17/18 on an Ubuntu master and 17/18 on a Windows 11 master, both with desktop-v0.1.8. The one red on each is `clock-push` meeting #559, which #561 fixes in the next desktop release. The 16 master lanes scored as 0.1.9's did: `master-win11` 18/0/4, `master-ubuntu` 22/0/0, `-compose` 21/0/1, `-k3s` 21/0/1, `master-win11-4gb` 18/0/4, `master-ubuntu-4gb` 22/0/0, both `-noavx` and both `-2gb` refused 2/2, `-update` 5/0/0 ×2, `-rollback` 4/0/0 ×2 and `-restarts` 3/0/0 ×2, each updating from the published 0.1.9. Both fixes are proven on the Windows master. `crash-mid-print` passes there: the retry under its key prints the sale once, where 0.1.9 (sw1, sw2) answered 501. And the clock phases' service stop now waits ("Waiting for service … to stop"), where 0.1.9 said "stop failed". sw2 was also red on `rediscover`, but it ran before the harness set a Windows guest's clock at boot (89efe31), so that check's green now is not counted as a product fix. `release/server-0.1.10` deleted. |
| T-3 desktop-v0.1.9 | done 2026-11-07 | **desktop-v0.1.9** is desktop-v0.1.8 plus three shell fixes, each found by the shop lanes: #561 (#559: a till whose clock was stepped corrects itself from the refusal's `Date`), #563 (#562: the proxy re-mints a cached token the master refused with `desktop_required`, and sends the request again once) and #568 (#567: the fiscal bridge tries again when its master answers a mint while it restarts, where it used to give up until LGR Desktop was restarted). `packages/desktop` changed in `enroll.rs`, `proxy.rs` and `bridge.rs` only. Two signed drafts were withdrawn, each for the defect its lanes found: 437437233 (#561 only) went 17/18 on `shop-win11` (`clock-push`, #562), and 437502837 (#561 + #563) went 17/18 on `shop-ubuntu` (`clock-push` again, #567). The third, 437747261 (run 42398992065, from 269371d4), ran beside the published server-v0.1.10 (`~/lgr-vmtest/run-desk-v019g.sh`, log `lanes-desk-v019h.log`): `shop-ubuntu` 18/18, `shop-win11` 18/18, and the desktop lanes code 12/0/7, key 11/0/8, msi 13/0/6 and ubuntu 3/0/16, none worse than 0.1.8, with `clock-skew` PASS on the three Windows cells. Found on the hub on the way: #565 (with prod's two pods, presence, Update now and the revoke notice were pod-local) → #566, deployed in v20261107-86d5eaeba1a2 before draft #3's lanes, whose `revoke` PASS on code and msi and one-way presence traces are its field proof. Published 2026-11-07 19:26 UTC from that draft: the tag's run said "Nothing to build", the 14 asset digests are the draft's, and desktop-ci passed on the tag. Offered by lgr-deploy e1e2d72: both new pods read `DESKTOP_RELEASE_VERSION` 0.1.9, and `/api/desktop/download/0.1.9` and its `.sig` answer 200 with the release's bytes. `run-v0110.sh` now runs its shop lanes on desktop-v0.1.9 and gates them at 18 of 18 again. Release log: FR-14 (#571). |
| T-3 the LAN verb `loss` (`lan-loss`) | done 2026-11-07 (lanes) | lgr-deploy#58 (merged 870238b). FR-20.110's LAN verb `loss <guest> <pct>`: `host_lan_loss` puts netem on each guest's own tap, for the packets from the other guest only (a `prio bands 4` root, netem on band 4, a u32 filter on the peer's address). A tap's root qdisc is what its guest receives, so both directions are egress and no IFB is needed; the host's own traffic to the guests and COM1's chardev stay whole, and only `vmtest-lgr-*` taps are touched. The till asks `lan-loss <pct>` and `lan-clear`; the clear answers with netem's own counters per tap, and the host clears again when the till's driver ends. The shop check `lan-loss` (the 19th, after `crash-mid-print`) is a flaky Wi-Fi: 10% of the packets each way while a sale prints, the sale under its key ending as one sale and one receipt, a run in which the loss dropped nothing FAILS, and the day's Z prints through the bridge once the loss is cleared. Self-tests 85/85 (`test-run.sh`, on mars from `git -c core.autocrlf=false archive`). Field: `shop-ubuntu` 19/19 twice beside server-v0.1.10 with desktop-v0.1.9; the second, with the counters, saw netem drop 15 of 149 packets (8 of 75 and 7 of 74), the sale answered 200 in 2 s, and one receipt printed. `run-v0110.sh` gates its shops at 19 since. Left of the LAN verbs: `drop-multicast` (`shop-corp`). |
| T-3 the LAN verb `drop-multicast` (`shop-ubuntu-nomcast`) | done 2026-11-07 (lanes) | lgr-deploy#59 (merged 8e4f8413) and #60 (dae53635). FR-20.110's last LAN verb, as a shop lane of its own: **`shop-ubuntu-nomcast`** is `shop-ubuntu` on a LAN that drops multicast, the LAN of `shop-corp` (trap 9). Once the till has booted and before its app is installed, `host_lan_drop_multicast` sets ONE nftables table of the bridge family per shop in one `nft -f` transaction: mDNS (224.0.0.251 and ff02::fb, UDP 5353) dropped to and from both guests' taps, one counted rule per tap, way and family. ⚠ The taps are matched by INDEX (`iif`/`oif`), never by name: libvirt gives `vnetN` to the next guest it starts, a roomler guest included, while an index dies with its tap. The rest of vmtest-net keeps its multicast. The app never meets the master's advert, not even in Windows' DNS-SD cache, so `discover` must list nothing AND the drop's counters, read before and after the look (the till's `lan-multicast`), must have caught frames from the till; `pair` must go by the typed address (a master chosen from a list FAILS); `rediscover` is NA in the matrix and the till alike (a moved master is found again only by its advert). The table is deleted when the till's driver ends, by `host_destroy`, and by the next `host_boot` after a killed run. Self-tests 105/105, 6 of 6 behavioural mutations caught (a seventh showed a refusal's cleanup was dead code: `nft -f` is atomic). Field on the published server-v0.1.10 and desktop-v0.1.9 (`mc1`): 17 PASS, 1 FAIL, 1 NA in 27 min. The till looked 51 s and was shown nothing while the drop caught 120 of its mDNS frames; the master's address was typed in, the six words matched and the CA was pinned, the lanes' first walk of the typed path; everything else green on that LAN, `lan-loss` included; over the lane the drop caught 648 frames from the till and 388 from the master, and zeus kept no table after. **The FAIL is a shell defect every shop lane carries, gjovanov/lgr#575**: a till whose app starts while its server is unreachable never opens its fiscal device (`start_bridges` reads the assignment once and gives up). `unreachable` and `pin-forged` restart the app while the master is away; on `shop-ubuntu`, `rediscover`'s own restart opens the device again (`ll2`: dead 12:45 to 12:55) and on this lane nothing does, so `clock-push` found it unheld. A tracked defect in `expected-failures.txt` until the desktop release that fixes it. **#60** came out of the same work: `host_run`'s ssh reads its stdin to the end (measured on mars), so `cmd_run`'s `… | while read` cell loop ran only the first (lane, method, type) group of a run, and `host_unreserve_stale` lifted one stale reservation per boot; fixed with fail-first mutations, 109/109 combined. Left in T-3: lgr#575 (the shell fix, `unreachable` asserting the device's return, desktop-v0.1.10), Win10 (no golden on zeus: a bake from an eval ISO), `soak`, the WAN cut (`wan-cut-day`, `no-external-wait`), `snapshot-revert` (T-7, after #549). |
| T-3 desktop-v0.1.10: a till asks for its fiscal device until the server answers (#575) | done 2026-11-08 | **desktop-v0.1.10** is desktop-v0.1.9 plus #576, the fix for #575, which the shop lane `shop-ubuntu-nomcast` found. The shell read its fiscal-device assignment once at start and gave up on the first failure, so a till whose app started while its master was away opened no device for the life of the process. In a shop that is a till booting before the master, restarting while the master updates at night, or the tills back first after a power cut. `bridge::fetch_assignment_until` asks again on presence's backoff (1 s, doubling, 60 s at most) until it answers, the app stops or the till is halted; only a final credential or a `403/404/410` stops it early (218 unit tests, 5 of 5 mutations caught). The lanes now ask for it where it happens: lgr-deploy#61, the shop `unreachable` asserts that the till holds its device again once the master is back, fail-first on 0.1.9 (`ud1`: 18 PASS, `unreachable` FAIL *"not held by it again 180 s on"*, nothing else), and `expected-failures.txt` carried the four cells until this release. Gate (draft 437892662, run 42421787867 from 5e83a535, `run-desk-v0110.sh`, the draft's own 14 bytes): `shop-ubuntu` and `shop-win11` 19/19, `shop-ubuntu-nomcast` 18 + its `rediscover` NA (its `clock-push` among the passes), and the desk lanes cell for cell as 0.1.9 (code 12/0/7, key 11/0/8, msi 13/0/6, ubuntu 3/0/16; `clock-skew` PASS on the three Windows cells). The till's log shows the fix at work: *"could not read the device assignment: server_unreachable; asking again in 1 s, and until it answers"* when `unreachable` restarted it with the master stopped, then *"the device assignment answered after 8 failed tries"*, COM1 opened and the device registered, held again 45 s after the master was. Published 2026-11-08 00:51 UTC from that draft. Its tag's run built nothing, the 14 digests are the draft's, and Desktop CI and CI passed on the tag. Offered by lgr-deploy `7f58329`: both new pods read 0.1.10, ArgoCD is Synced and Healthy, and through `/api/desktop/download/0.1.10` the installer, the MSI and both `.sig` answer 200 with the release's sha256. FR-14's log is #577. #575 is closed with the proof, and its four expected-failure cells are gone (lgr-deploy#62). |
| T-3 the WAN verb `cut`: `wan-cut-day` and `no-external-wait` | done 2026-11-08 (lanes) | lgr-deploy#63 (merged 4ea7b45). FR-20.110's WAN verb `cut`: the shop's line down and its LAN whole. `host_wan_cut` cuts both guests off everything routed through vmtest-net's gateway, and off the gateway's DNS. ⚠ FR-20.110: a WAN cut acts on the routed uplink only, never on the LAN, so its table (bridge family, one per shop, taps by index, as `drop-multicast`'s) has rules only on the bridge's `input` hook (a guest's frames up to the gateway: IPv4 outside the LAN libvirt names, DNS at the gateway, IPv6 neither link-local nor multicast) and its `output` hook (the gateway's frames down a tap from outside), none on `forward`; the LAN's prefix comes from libvirt's netmask. `drop-multicast` and the cut now share one set of bridge-table helpers (one transaction per table, counters by comment, record `nft-<host>`, deleted after the till's driver, by `host_destroy` and by the next `host_boot`). Two shop checks after `lan-loss` (the shop lanes are 21 checks now): **`wan-cut-day`** (AC 17), a day of business through the window under the cut (two card sales printed, a customer and two invoices issued one after the other, a cash sale, a goods receipt of a new article, the day's close and its Z), FAIL if the cut caught nothing from the till; **`no-external-wait`**, no business request of that day waited on what the cut took away (3 s; 30 s for what waits on the device on the LAN). Self-tests 119/119. Field, first run (`wc1`, published server-v0.1.10 and desktop-v0.1.10): **21/21**. The cut caught 32 frames from the till and none from the air-gapped master; under it sales CS-2026-00005/00006 printed (receipts 0000109/0000110), invoices INV-2026-00001 then 00002, cash sale CS-2026-00007, goods receipt SM-2026-00001 (4 in stock), Z 0017; the slowest of 13 requests without a print 69 ms, the close 1.7 s. Observed, not asserted: the invoicing cash sale printed no fiscal receipt (dev SUPTO mode). Left in T-3: Win10 (no golden on zeus; only an LTSC 2021 evaluation ISO is public, and LTSC 2021 ends 2027-01-12), `soak` (72 h of zeus), `snapshot-revert` (T-7, after #549). |
| T-3 Windows 10, and LGR's own Windows goldens | done 2026-11-08 (lanes) | lgr-deploy#64 (squash-merged a88836be). goran: a regal PC runs Windows 10. `vmtest/goldens/windows/bake.sh` bakes LGR's own goldens (`win10` or `win11`) from Microsoft's evaluation ISOs, pinned by sha256, always to a NEW file, and proves each one: SSH with the vmtest key, its build, its evaluation days, and automatic Windows Update off. `win10-ltsc-20261108.qcow2` is Enterprise LTSC 2021 (19044, evaluation to about 2027-02-06); `win11-lgr-20261108.qcow2` is Enterprise (26200, 89 days). The Windows 11 bake sat 40 minutes under Setup's "quit?" dialog: roomler's recipe holds ENTER for 60 s and the presses hit Cancel, so ENTER now goes only while the CD prompt is up. The vmtest account's password is made at each bake and written down nowhere. Lanes: `master-win10` 18 PASS, 0 FAIL, 4 NA (a Windows master's); `shop-win10`, its till Windows 10 too, **21/21**. Its first run found `wan-cut-day`'s assumption: a Windows 10 LTSC till sends nothing outside in a whole trading day (till out 0, the master's 7 proving the cut), so the till now reaches outside itself under the cut (a connect to 1.1.1.1:443 and a DNS question at its gateway): both must fail, and each of the till's rules must have met them; the re-run caught out 3, dns 6. LGR's Windows 11 golden (lgr-deploy#67, draft): `master-win11` 18/0/4 and the desktop cells 12/0/7 and 11/0/8 as on roomler's, with `clock-skew` now made deliberately (a desktop guest is put 3 h ahead, Windows Time stopped) where it used to rely on roomler's golden booting 8 h off. Its faster boot found **lgr#587**: LGR Desktop saved its keystore non-atomically, the bridge read it mid-save at startup, took the till for unregistered and gave its fiscal device up until LGR Desktop was restarted; fixed by lgr#588 for desktop-v0.1.11. Left: moving the Windows 11 default to LGR's golden after desktop-v0.1.11's gate on it, before roomler's evaluation ends on 2026-11-30. |
| T-3 desktop-v0.1.11: the keystore written whole (#587) | done 2026-11-09 | **desktop-v0.1.11** is desktop-v0.1.10 plus #588, the fix for #587. `shop-win11` found it on LGR's own, faster Windows 11 golden. `keystore::save` truncated the registration record and then wrote it, while presence and the bridge each minted a token at every start. So the bridge read a half-written record, took the till for unregistered, and gave its fiscal device up for good. Now the record is written whole (`write_atomically`), changed under one lock (`keystore::update`), and `enroll::registered` looks a second time. Gate on LGR's golden (draft 438513258 from `3f9f8b06`): four shops 21/21 (nomcast 20 + NA). The desk cells were 12/0/7, 11/0/8, 13/0/6 (its second run, after lgr-deploy `05c0010` waits for the guest's DNS) and 3/0/16. Published 2026-11-09 13:41 UTC; its tag built nothing and the 14 digests are the draft's. Offered by lgr-deploy `e81cec1`; FR-14 log #593. #587 closed. |
| T-3 `restore-lock` and `snapshot-revert`: #549's field proof | done 2026-11-09 (lanes) | lgr-deploy#66 (merged 0edc42c1); the shop lanes go to 23 checks. `restore-lock` puts a master's database alone back. `snapshot-revert` puts its whole system disk back with the backup drive kept (`qemu-img` on the master's overlay while it is off). Each issues one number of every legal series first. Then numbering must lock as `restored` by the mark (#579), issuing answers 409 `series_frozen`, and once the last numbers are recorded every series resumes above them. Four runs found four things on the way: `restore-lock` must run before `rediscover`, whose move cuts the till's COM1 (734eaf7); it must sign in from the live window, whose launch secret changes at every app start (6ba25a7); the product bug #596 (below); and a window `clock-push` signed out must still give its launch secret (d673cd4). On server-v0.1.11 both checks are green on all four shops: `shop-ubuntu`, `shop-win11` and `shop-win10` 23/23, `shop-ubuntu-nomcast` 22 + its `rediscover` NA. #549 closed. lgr-deploy#70 removed its eight expected-failure rows. Left: lgr-deploy#68, the till's COM1 dead after `rediscover`, so `clock-push`'s device half cannot fail. |
| T-3 server-v0.1.11 | done 2026-11-09 | **server-v0.1.11** is master at 2e3452c9: 0.1.10 plus #582 (#581, a master's nightly never ran: `backupTick` took only orgs with `settings.backup.enabled`, which nothing on a master set) and #579 (#549, the legal mark beside the node token and on the backup drive, checked at start and by `series-lock-tick`). Its 17 master lanes all passed (`run-v0111d.sh`): `master-win11` 18/0/4, `master-ubuntu` 22/0/0, `-compose` and `-k3s` 21/0/1, the two `-4gb` lanes as before, the four refused lanes 2/2, `-update` 5/5, `-rollback` 4/4 and `-restarts` 3/3 on both OSes from the published 0.1.10, and `master-win10` 18/0/4. Its four shops are green at 23 checks, beside the desktop-v0.1.12 draft. Tagged on 2e3452c9 on 2026-11-09 and published 22:45 UTC from its lane-tested rehearsal, run 42518215223 ("Nothing is rebuilt"). It is a prerelease, and `verify-v019.sh` with `VER=0.1.11` gives fails=0: 24 assets byte-identical, 7/7 `.asc`, HOME.json 0.1.11 at 2e3452c9 with SUPTO 6, GHCR serving the archive's image (config a0775b808b90), and provenance on the 4 packages. #549 closed; #581 was closed on soak-t2's nightly. |
| T-3 desktop-v0.1.12: the bridge's liveness (#591) and the window's proxy after a move (#596) | done 2026-11-09 | **desktop-v0.1.12** is 0.1.11 plus #594 and #597. #594 (#591): the fiscal bridge pings a hub that has been quiet for 20 s and gives the connection up after 60 s of silence. soak-t2's till printed nothing after its master's update on Windows, whose connections died without a close (#590). #597 (#596): after its master moved address, the window's proxy minted every new token at the old address, so ten minutes later every page answered 503 `desktop_token_failed`. `v0111c-shop` found it when `restore-lock`'s server stops pushed `rediscover` past the token's 10 minutes. Gate (`run-gate0112b.sh`, draft 439313648 from `ad32e557`, LGR's golden, beside server 0.1.11): four shops green at 23 checks, with `rediscover` passing after `restore-lock`. The till's log shows the proxy minting again at the new address. The desk cells were 12/0/7, 11/0/8, 13/0/6 (first run) and 3/0/16. Published 2026-11-09 23:22 UTC; its tag built nothing, and the 14 digests equal the draft's and the files the lanes ran. Offered by lgr-deploy `c2378a9`: both pods read 0.1.12, and the hub's downloads carry the release's sha256. FR-14 log #617. #596 closed; #591 waits for the soak's update. lgr-deploy#67 (merged c3bc08a3) made LGR's own Windows 11 golden the default. Roomler's `win11.qcow2` goes after 2026-11-30, and LGR deletes it then. |
| T-3 `soak` | run 2026-11-10 to 2026-11-13: 12 PASS, 2 FAIL, both explained | lgr-deploy#65 (merged 1efcb637): the lane `soak-win11`, a Windows master and two tills, each selling on its own Eltrade, for `SOAK_HOURS`. The update from N-1 to N is brought by hand at 36 h, the nightlies go to the USB drive, and a sampler records memory, handles, logs and health. Two 2 h trials: soak-t1 skipped its window because node was not staged on the tills. soak-t2 (0.1.10 → 0.1.11) went 11/3 and found #590 (the update moves the firewall rule before stopping the old server; #595 fixes it for updates from 0.1.12), #591 (above) and #592. #592: no log is ever rotated (8.2 MB a day with one till); #600 rotates them for 0.1.12. soak-t2 also showed #581's nightly on 0.1.11. 570314d: a nightly due while an N-1 older than 0.1.11 runs is excused, and said, only for days that ended before the update. N must take its own, so the 0.1.10 → 0.1.11 window does not go red on #581. The 72 h run (`run-soak72.sh`, N = 0.1.11's rehearsal bytes, N-1 = server-v0.1.10, tills on desktop 0.1.12) first started at 2026-11-09 23:22 UTC. Its till 2 never traded: eaf7bfe made it sign in as its own cashier (a manager, so that the two tills hold two POS sessions), and assigning a device to a desktop needs the admin role or `admin.settings` (403). It was stopped at once. lgr-deploy#71 (merged c1c12a9d) has the founder assign till 2's device, and the till then trades as its cashier. Restarted 2026-11-10 00:01 UTC (`soak72-20261110-000138`): `soak-tills` PASS, both tills ready. At the first collection, each till had its own POS session, and 30 sales, all printed. The window ran to its end, 2026-11-13 00:07 UTC, and was judged at 00:20: **12 PASS, 2 FAIL**. `soak-alive`: 867 samples over 72.1 h, health 200 in every one (slowest 35 ms), nothing started again outside the update. Growth once warm, against its budgets: memory supervisor +0.18, API +0.75, mongod +2.06 MB an hour (0.5, 2, 3; mongod's is its cache filling to the cap the server sets); handles +1.29, +0.13 and +0.28 an hour (5, 20, 20). `soak-backup`: three nightlies due, two on the drive with their files sidecars, the first excused on 0.1.10 (#581). `soak-update`: 0.1.10 → 0.1.11 in 22 s at 36 h, confirmed; both tills' bridges registered again by themselves within about half a minute, and each till printed 2155 of 2155 sales from then on. That is #591's field proof: closed. One sale inside the switch was saved without a receipt (till 2): #590, whose fix takes effect for updates from 0.1.12. `soak-logs` FAIL as expected: 0.1.11 rotates nothing, and its largest log is on its way to 3.9 GB in a year (#592, fixed in 0.1.12). `soak-load` FAIL, from the harness: its two device simulators ran in Windows tasks made by `schtasks`, which Windows stops after 72 hours, and they were started four minutes before the window. Both devices stopped answering four minutes before the end: the last 4 sales of each till were saved and not printed, day 18's close was refused (`503 fiscal_error`, as it must be without a device), and the devices' own counts were never read. Until then trading was clean: 4315 and 4314 sales printed, each on its own device receipt number, and 17 days closed with a Z on each till (Z 0013 to 0029: the simulator is born at closure 12, which the judge's closure rule had not allowed for, lgr-deploy PR #75). lgr-deploy#76 (PR #77) lifts the tasks' limit, and lgr-deploy#78 holds three smaller notes on the lane. Noted, not judged, and open: a sale's median time rose from 650 to 693 ms over the 18 days on both tills; the API's processor time per sample went from 2.3 to 4.1 s over 0.1.10's 36 hours and read 3.0 to 3.5 s on 0.1.11; the API's memory took one step of about 15 MB at 0.1.11's nightly; the supervisor's rose by 0.18 MB an hour on both versions. A second window on the fixed harness, from 0.1.12 to 0.1.13, would settle the last two, read the devices at the end and show rotation over days. |
| T-3 server-v0.1.12 | done 2026-11-13 | **server-v0.1.12** is master at 4a473278: 0.1.11 plus #600 (#592: a master's logs start over past 20 MB, five kept) and #595 (#590: every switch stops the server before its firewall rule moves, which takes effect for updates FROM this release, since the installed version's helper does the switch), and what the API gained up to that commit. Its lanes ran on 2026-11-13 from the signed rehearsal 42738610070 (`run-v0112.sh`, harness ffaa776 = lgr-deploy master plus PR #72 and PR #73, N-1 = server-v0.1.11, tills on desktop 0.1.12). Four shops green at 23 checks (`shop-ubuntu-nomcast` 22 + its `rediscover` NA). `rediscover` ends "the till's COM1 follows it to <address>:8299" and `clock-push` reads a live device ("frames 371 -> 380, a status read 200"), which closes lgr-deploy#68. The 17 master lanes: `master-ubuntu` and `master-ubuntu-4gb` 23/0/0, `-compose` and `-k3s` 22/0/1, the four refused shapes 2/2, `-update` 5/5, `-rollback` 4/4 and `-restarts` 3/3 on both OSes from the published 0.1.11; no lane was refused. `log-rotate` passed at once on the four Linux lanes (within 66 s on the plain .deb, about six minutes on the 4 GB, Compose and k3s lanes). The three Windows lanes (`master-win11`, `master-win11-4gb`, `master-win10`) first read 18/1/4: on Windows the new check read its list of findings as one thing whatever was found, so it failed on any server (lgr-deploy PR #73, fixed by 49aa8f6). Run again with that one fix (`scratch-v0112b`, d3068ce, label `v0112b-dispatch`) they read 19/0/4, rotation done within 3 to 6 s, including what only Windows can refuse: emptying a log its child holds open. #592 closed. Tagged on 4a473278 and published 2026-11-13 07:06 UTC from the rehearsal ("Nothing is rebuilt"). It is a prerelease, and `verify-v019.sh` with `VER=0.1.12` gives fails=0: 24 assets byte-identical, 7/7 `.asc`, HOME.json 0.1.12 at 4a473278 with SUPTO 6, GHCR serving the archive's image (config a2ddccc0b682), and provenance on the 4 packages. Its notes open with a Known issue: the release predates offers (#712) and product suppliers (FR-28), so an org that uses either moves only to a master on 0.1.13 or newer. It does not carry #703 (the backup compresses off the event loop), which is 0.1.13's. lgr-deploy PRs #72, #73 and #75 merged (8390175). Left for T-3 then: #590's proof, an update FROM 0.1.12 (the next row), and a second soak window on the fixed harness. |
| T-3 #590's proof: an update from 0.1.12 | done 2026-11-13 | A 2 h soak trial (`soak590b`, harness lgr-deploy ce4f0de: a Windows 11 master from the published server-v0.1.12, two tills on desktop 0.1.12) updated its master to 0.1.13 an hour in. 0.1.13 was the signed build of master at 3de0f20a (run 43387104611), whose `packages/server` differs from 0.1.12's only in the version number, so the switch ran in the code 0.1.12 ships. It was applied in 13 s after its backup, and the helper confirmed it five minutes later. The master's own log, the API's log and Windows's firewall log, on one clock (UTC): the server closed its connections at 09:30:25.745 and its last child had stopped by 09:30:26.246; the rule was deleted at 09:30:26.837 and added for 0.1.13 at 09:30:26.879. The API closes the bridges itself on a stop (close code 1012). Each till's bridge logged `disconnected …, retrying` within a few milliseconds of that. The tills' clocks run 2.3 s and 2.0 s behind the master's, measured on two later events both sides log. Each bridge tried once into the starting server's 502 six seconds later (#567's fix at work) and was registered 8.1 s after the stop, before the update command had returned. With 0.1.10's helper, in the 72 h soak, the same bridges noticed 20 s and 28 s after the new server was serving. No sale fell inside the 7 s the server was away. Each till's day ended right behind the switch, and both Z's printed at the first try. Each till printed 120 of 120 sales, none asked twice, and closed 4 days; each device's own count agrees. **13 PASS, 1 FAIL.** `soak-handles` on mongod is one step of 254 handles in the sample after the trial's forced backup, on 0.1.12 half an hour before the update. The count is flat before and after, and flat on 0.1.13. soak-t2 showed the same single step, and the 72 h soak, which forces no backup, read +0.28 an hour. That red was the harness's: lgr-deploy#82, fixed by #83 (merged ef6beedf), where a trial judges a process from five minutes after the forced backup it saw. Judged again by the fixed harness, both trials read `soak-handles` PASS, and no other verdict of this one moves. #590 closed. Found on the side: #735. A till's presence reads the starting server's 502 as a refused credential, shows "Signed out" and comes back 65 s after the stop; #567 fixed that reading in the bridge and left presence. Fixed by #736 (merged 6fff6df0), which ships with the next desktop release. A first start at 08:07 UTC was stopped: the harness's fix for lgr-deploy#76 lost a race and till 1 had no device (lgr-deploy#81). The lane keeps none of the master's own logs; they were read from the guest while it ran. Left for T-3: a second soak window on the fixed harness. |
| T-3 `soak`, the second window | run 2026-11-13 to 2026-11-16: 14 PASS, 0 FAIL | `soak72c` (`run-soak72c.sh`): a Windows 11 master from the published server-v0.1.12, updated at 36 h (2026-11-15 03:12 UTC) to 0.1.13, the signed build of master at 3de0f20a that `soak590b` applied. Harness lgr-deploy 71b80b4 (master 48cafa21 holds it): the simulators' tasks carry no time limit (both say `task time limit PT0S`, lgr-deploy#76), a trial's forced backup is not read as a leak (lgr-deploy#82), and two changes of this day. **lgr-deploy#84** (PR #85): the result protocol left a copy of a lane's results table in the runner's `/tmp` for every result line, 10,804 files by 2026-11-13, the oldest from the harness's first live day; `_results_set` now rewrites its table in place, and the self-tests count what they leave behind. **lgr-deploy#86**: `LGR_VMTEST_TILL2_ARTIFACT` lets the soak's till 2 install a desktop build of its own. So the window's two tills run two builds: till 1 the published desktop 0.1.12, till 2 the signed draft of 0.1.13 (master at ad1bde64: 0.1.12 plus #736). The update is the restart #736 is about: on 0.1.12 each till's presence logged `the server refused this desktop's credential` five seconds after the stop and came back a minute later (`soak590b`, #735), and this window shows the old reading and the new one side by side. Setup read at 15:12 UTC: every install check PASS, `soak-till2-build till 2 installs LGR.Desktop_0.1.13_x64_en-US.msi …; till 1 installs LGR.Desktop_0.1.12_x64_en-US.msi`, `soak-tills` PASS. A first start at 14:47 UTC (`soak72b`, both tills on 0.1.12) was stopped after fifteen minutes to give till 2 its build. Before it, a shop lane on the draft (`d0113-shopwin`: `shop-win11`, server 0.1.12, 14:19 to 14:43 UTC): 22 PASS, 1 FAIL. The FAIL is `clock-push`, and the lane's own: the master's clock, set three days ahead, was back at true time within 76 s, so the person's sync was rightly answered 200 (lgr-deploy#80, seen on Windows 10 until then). That lane could not show #736: neither its till's log nor the morning's on 0.1.12 holds a refusal. What both hold is **#741**: presence's backoff step was set back only by a Close frame, and a server that restarts reaches a till as a read error, so the wait before the first retry doubled from one outage to the next (2.6 s, 7.6 s and 8.1 s on three restarts in a row, each after a good connection; 60 s on a later one that the bridge was over in 2.6 s). Fixed by #742 (merged 22e2b725: a link that authenticated starts the count over; Desktop CI ran its test on Linux and Windows). It ships with the next desktop release, and its lane proof waits for the lane host. The window ran to its end, 2026-11-16 15:11 UTC, and was judged at 15:15: **14 PASS, 0 FAIL**. `soak-load`: each till closed 18 days with a Z (0013 to 0030) and printed every sale, 4321 of 4321 and 4320 of 4320, none asked twice, with 18 invoices each. Each device's own count agrees (4321 and 4320 receipts, closure 30, 18 reports, nothing voided), which the first window could not read. `soak-alive`: 865 samples over 72.0 h, health 200 in every one (slowest 29 ms), none more than 301 s after the one before, nothing started again outside the update. Growth once warm, against its budgets: memory supervisor +0.18, API +0.84, mongod +2.65 MB an hour (0.5, 2, 3); handles +1.61, +0.14 and +14.48 an hour (5, 20, 20). `soak-logs`: 22.3 MB a day against 50 (1.8 to 68.8 MB), and rotation over days as #600 built it: the API's log started over past 20 MB three times, 22.3 h apart (2026-11-14 13:35, 11-15 11:55 and 11-16 10:15 UTC), and no file ever read above 20.1 MB. Three copies were kept at the end; 72 h is too short to reach the five kept, so the window never saw one dropped. `soak-backup`: four nightlies due and four on the drive with their files sidecars, beside the backup the update takes itself. `soak-update`: 0.1.12 to 0.1.13 in 20 s (asked 03:12:08 UTC on 11-15, back 03:12:29), confirmed; each till printed 2159 sales on 0.1.13 and none was refused inside the switch. **#736's field proof** is each till's own log at that update, read on 11-15 and again from the copies the lane takes at its end. Both lost the server at 03:12:17.2. Till 1 (desktop 0.1.12) logged `the server refused this desktop's credential` 11.1 s later and `presence: authenticated` 71.4 s after the loss. Till 2 (0.1.12 plus #736) logged no refusal and was authenticated 17.1 s after the loss. Both bridges were registered again 12.2 s after they dropped, and each till's next sale printed at its first try. #735 holds the whole reading, with the server's own log beside the tills'. **mongod's handles are a step and not a trend, and the forecast (lgr-deploy#78) was half right.** 0.1.12's mongod took one step of 250 at its first nightly with data (02:00 UTC on 11-14) and stood still for the 25 h after it, the next nightly included: +5.8 an hour by least squares, as forecast. 0.1.13's took 274 at its first (02:00 UTC on 11-16), where 75 to 110 was forecast, and stood still for the 13 h after it. That step fell in the middle of its 28.7 judged hours, where a least-squares line reads a step at its steepest: +14.5 an hour, 72% of the budget. The same step in a shorter life would read over it, so full windows want what lgr-deploy#83 gave trials: a life judged from its first backup with data. mongod's memory has the same shape in small: its cache fills at about +2 MB an hour on both versions (the first window read +2.06), and a step of about 8 MB at the nightly lifts 0.1.13's figure to +2.65. What the first window left open, read again here. The supervisor's memory rose +0.17 and +0.18 MB an hour on 0.1.12 and 0.1.13 (4 to 11 MB in 36 h each, the last 12 h no flatter), the rate 0.1.10 and 0.1.11 showed: four processes on four versions, so it is the supervisor's own and steady, and no process has lived past 36 h to show whether it levels (#784). The API's memory takes one step at a process's first nightly with data (about 10 MB on 0.1.12, 15 MB on 0.1.13) and none at the next (11-15, on 0.1.12): a step per life, not per night. The API's processor time is a step too, not a slope: 2.4 s per five minutes until day 6 opened (20 h in), 4.1 s within ten minutes of that and from then on, mongod's and the supervisor's stepping a little with it; after the update the new process read 3.3 to 3.8 s at once and 4.1 by the end. In the first window the same step came as day 8 opened. Its cause is not found (#785). A sale's median time rose again over the 18 days, from 645 to 702 ms on both tills (650 to 693 in the first window). Noted, not judged: the verdict's "its device held again 14378 s after the update" for till 1 is that till's next day opening and not an outage (its day had opened 3 s before the update, and its next sale printed 58 s after it); till 2's day-9 close was in flight, and went through at its second try after 17 s; one moment (20:08 to 20:10 UTC on 11-15) holds the window's three slowest sales, 1.6, 2.6 and 7.0 s, each printed at its first try, and nothing in the samples marks it. The judge prints "hour 3 UTC" for an hour that is the org's 03:00 in Europe/Berlin. The till's build of 0.1.13 was a fixture for this window only (0.1.12 plus #736, without #742): its draft is deleted, never published. Left for T-3 then: #742's lane proof (the next row). |
| T-3 desktop-v0.1.13: presence after a master's restart (#735, #741) | done 2026-11-16 | **desktop-v0.1.13** is 0.1.12 plus #736 and #742, with #765's line in the shell's page (`translate="no"`). #736 (#735): presence read a starting server's 502 as a refused credential, showed "Signed out" and tried again a minute later; an answer that names no code is now "the server did not answer". #742 (#741): presence's count of failed tries went back to zero only on a Close frame, so the wait before the first retry grew with every outage the app had seen; a session that authenticated now starts it over. Gate (`run-gate0113.sh`, draft 446795926 from `cb7d18c5`, harness lgr-deploy 599451d = master with #87 and #89, LGR's golden, beside the published server 0.1.12): the four shops green at 23 checks (`shop-ubuntu-nomcast` 22 + its `rediscover` NA) and the desk cells 12/0/7, 11/0/8, 13/0/6 and 3/0/16, all eight on their first run. **#742's lane proof**, from the four tills' own logs: 55 outages and no refusal line. After a session that had authenticated, the first retry came 2 s after the loss: on the two Windows masters 11 restarts read 2.1 to 4.1 s and 2 read 9.6 s, level with the fiscal bridge, and right after an outage of 62 s the next restart read 2.6 s and 3.1 s. The same lane without #742 read 2.6, 7.6 and 8.1 s, then 60 s. The rule written down before the gate, "nothing over 45 s", was wrong: 11 outages took longer, each a master that was itself away (a Linux master in these lanes serves again 30 to 60 s after a start, and `snapshot-revert` powers the master off twice; the bridge's own tries failed for 23 s or more in each). In three of them presence came back 25, 30 and 55 s after the bridge: #767, open. The same lanes settle the harness's lgr-deploy#80, now closed: `clock-push` held its three-day skew to the end on both Windows masters (lgr-deploy#87), so AC 58's "the server clock is off" refusal is proven on a Windows 10 master too; and the old certificate a Windows 10 master's own probe read after `rediscover` was a resumed TLS 1.2 session's, since a new process and the host's client both read the new one (lgr-deploy#89). What is left there is the probe's wording and its three-minute wait (lgr-deploy#91). The candidate was built four times, because a change under the shell's paths before the gate means a rebuild: #765 and #768 on 11-15, #776 (one workspace line of the lockfile) on 11-16; no lane ran a withdrawn draft. Published 2026-11-16 18:32 UTC; its tag built nothing, and the 14 digests equal the draft's and the files the lanes ran. Desktop CI's smoke lost two races of its own on the way, both in its `revocation` case and neither in the shell: #768 (the notice was pushed while presence was still in its backoff) and #788 (the state was asked the instant the shell said it was revoked, and saying so comes first by design). The tag's own run hit the second: red once, green on a re-run of the same build. Offered by lgr-deploy `6fa81f9`: both pods read 0.1.13, and the hub's downloads carry the release's sha256. FR-14 log #789. Left for T-3 then: a 2 h soak trial for lgr-deploy#88 (the next row). |
| T-3 `soak`, the trial for lgr-deploy#88 | run 2026-11-16: 13 PASS, 1 FAIL | `soak88` (`run-soak88.sh`; the harness is lgr-deploy master's `vmtest` merged with #88's head, and the merge 401184d has the same tree): a Windows 11 master from the published 0.1.12, updated by hand to 0.1.13 at one hour, both tills on the published desktop-v0.1.13, a sale a minute, 2 h. **The FAIL (`soak-load`): one sale of 239 was saved without its receipt, outside the update** (till 1, day 4, sale 7: "Fiscal bridge disconnected"). Till 1 printed 119 of 120 and till 2 119 of 119; both closed four days with a Z, and each device counts 119. That till's bridge logged the loss in the sale's own second and registered again 4.0 s later; its presence link, the other till and the master (no restart, health 200 in 7 ms) show nothing. **The cause is found and reproduced: #811.** On Windows a blocking receive that times out as data arrives fails with error 997, and that data is lost. The bridge reads with a 500 ms receive timeout and then reads again, and the frame it lost was the hub's command. On a Windows 11 PC, over loopback: 25 losses in 37,482 sends timed to race the timeout, one counter each, and none in the same sends when waiting with a poll. It is one sale of 17,849 in the soak lanes (301 till-hours), and the same logs hold one such drop of the presence link (`soak72c`, back in 2 s). The shell has read this way since desktop-v0.1.4 (the bridge) and 0.1.7 (presence). #811 also names the bridge's backoff, which carries over between outages as presence's did before #742 (the 4 s here would have been 2 s without the failed try the update had left), and the reason missing from the bridge's log line. **What the trial had to show for lgr-deploy#88, shown:** the nightly on the org's clock (`soak-nightly hour 21 Europe/Berlin, 20:00 UTC`, its bundle written at 20:03:03 UTC, `soak-backup` counting 1 due and 1 on the drive in the same words); log sizes from handle lengths (2.0 to 4.2 MB a tenth at a time, the last sample equal to the files' sum, where the listing's moved in steps of up to 0.3 MB and ended 0.1 MB short); the `windows-update … off` line naming what it leaves running; and `soak-memory` and `soak-handles` PASS with the nightly inside the judged span (mongod's handles +0.00 /h: the 254 a backup opens come with the first backup a mongod life sees, and the nightly nine minutes later opened none; the API's memory +12.10 MB/h of a trial's 20, where the same span without a nightly read about -1). **At the update:** applied in 13 s, neither till logged a refusal, the bridge was back in 8.1 s and presence in 9.1 s on both, and no sale was refused. lgr-deploy#88 is merged. Two defects of the lane itself are lgr-deploy#93: `soak-update` read till 1's device as held again 1802 s after the update when it was held before the phase ended, and the lane keeps none of the master's logs, which is why the cause had to be found from the till's side. Left for T-3 then: #811 (the next row). |
| T-3 desktop-v0.1.14: a socket read that times out loses a frame (#811); T-3 done | done 2026-11-19 | **desktop-v0.1.14** is 0.1.13 plus #817 (squash `43042efa`), the fix for #811: the shell never reads the hub's sockets with a receive timeout. On Windows a blocking receive whose timeout runs out as a frame arrives fails with error 997 and loses that frame. The bridge read that way in 500 ms slices since 0.1.4, presence in 5 s slices since 0.1.7. Both loops now read through `socket.rs`: the socket is non-blocking, what the TLS and WebSocket layers already hold is read first, and only then does the loop wait on the socket (`WSAPoll` on Windows, `poll` elsewhere). A send is a blocking write with a 15 s limit. The bridge's backoff starts over after a session that registered, as presence's does since #742, and both drop lines name their cause. The proof is the race test `frames_that_race_the_end_of_a_wait_all_arrive` (128 connections for 150 s, each frame timed to the end of the reader's wait): the old read lost 16 of 37,480 frames, `socket.rs` 0 of 37,478. The eleven socket tests and the backoff test pass on Windows, Linux and macOS (Desktop CI 43981494324, 43981572970). Gate (`run-gate0114.sh`, draft 450671307 from `43042efa`, harness lgr-deploy 3a89f4c, LGR's golden, beside the published server 0.1.12): the four shops green at 23 checks (`shop-ubuntu-nomcast` 22 + its `rediscover` NA) and the desk cells 12/0/7, 11/0/8, 13/0/6 and 3/0/16, all eight on their first run. From the four tills' own logs (`gate-tools/gate-811.sh` on the build host): no error 997 and no refusal line. There were 127 bridge drop lines and 56 presence outages, each naming its cause. After a session that registered, the bridge's first try came 1 s after a close frame (33) and 2 s after an error (8), the same at a run's first outage as at its last. **The 2 h soak trial** (`soak811`, `run-soak811.sh`, harness lgr-deploy#95's head 8aebad3) ran a Windows 11 master from the published 0.1.12, updated by hand to 0.1.13 at one hour, with both tills on the draft. 14 PASS, 0 FAIL. There were 241 sales (120 and 121), every one printed, and each device's count is equal. The only drops were the update's restart: all four links in the same second, the bridges back 9 s later and presence 11 s later, inside the update's 20 s. It is also the lane proof of lgr-deploy#93's second item: the master's four logs came home (lgr-deploy#95, merged as 7a98bb5; lgr-deploy#93 is closed). Two hours are 4 till-hours against about one loss in 300, so the soak shows no regression; the rate is the test's to prove. Published 2026-11-19 04:38 UTC. Its tag built nothing, the 14 digests equal the draft's and the files the lanes ran, and Desktop CI on the tag passed on its first attempt. Offered by lgr-deploy `8fb76ef`: both pods read 0.1.14, and the hub's downloads carry the release's sha256. FR-14 log #874. #811 is closed. Its point 4, whether the hub should hold a command a few seconds while a bridge reconnects, is #869, the owner's to rule. **T-3 is done**, and with it P1-11. |
| T-4 ephemeral node keys, the WAN verbs, global-eph, the test builds | done 2026-11-19 | #877 (`register --key`), #878 (the test-keys switch) and #883 (the server package's test build); lgr-deploy#109 (the WAN verbs throttle, latency and loss) and #110 (global-eph's stack with its stubs, guard and proof, which found #881) |
| T-4 the lanes' route to global-eph, and the first linked master | done 2026-11-20 | lgr-deploy#112 (the route, refused to every other source on both ends of it, with a TLS front under a name and CA of the run's own) and #113 (`master-ubuntu-control`: registered at Control with an ephemeral key, its uplink up on both sides, its health on global-eph, a WAN cut seen on both sides and recovered without help, and a revoke that stops both sockets and deletes the node; 8 checks live, `signature` NA for a test build) |
| T-4 the linked shop: AC 26 and AC 27 | done 2026-11-21 | lgr-deploy#114–#116; #891 (global's record of what a master sends: Control means control), #892 (a master's mail survives a month without lgrai.app) and #895 (signing in to an org homed elsewhere, which the lane's first run found). The lane's runs found two defects that left a Linux master printing no PDF: the `.deb` took a stub `libasound2` on Ubuntu 24.04 (#896, fixed by #898 and #899) and the PDF browser's sandbox was then refused for the service user (#901, fixed by #904: an AppArmor profile in the package and a start check that prints a page). Clean pass from a test build of #904 on a stock Ubuntu 24.04 guest with nothing switched off: `link-control` (AC 26) and `outbox-30d` (AC 27). Open: #905 (a container master prints no PDF, because of Docker's seccomp profile; the owner's decision) |
| T-4 `revocation`, `pin-offline`, `licence-expiry`, `revoke-continues` | done 2026-11-21 | lgr-deploy#117. 13 PASS, 1 NA, 0 FAIL in 51 minutes on a stock Ubuntu 24.04 guest. AC 25 (FR-20.40): a session of the run admin was honoured, then their lgrai.app password was changed; the master had refused the session by the harness's first ask, 31 s later (the identity feed ticks every 30 s), the local password set before the change no longer signed in, and a new one set after it reached the master. AC 24, asked of the local password because the PIN is a till's sign-in: with the line cut it signed in, and neither the lgrai.app password nor the one the org moved with did. AC 60 (FR-20.55): the clock 155 days ahead, past the pilot and its grace, the licence restricted by a licence, reading, an export, the SUPTO export, a payment and a POS day's close answered, a new invoice and a new cash sale refused with 402. AC 53, through the API: both sockets stopped as revoked within 16 s and the shop went on, a day of documents numbered on from the last and a POS day opened and closed; no till and no fiscal device. No defect in lgr: the first run's one failure was the harness's own guest code |
| T-4 `no-secrets` | done 2026-11-21 | lgr-deploy#119. 14 PASS, 1 NA, 0 FAIL in 51 minutes on the same lane and TEST build (lgr `c57cf0e6`). AC 23: ten secrets of the run's own org were looked for in everything global sends its master and in the move's bundle: the person's password hash, the local credential's verifier, OAuth and integration tokens planted where the move must drop them (`users.oauthProviders`, the person's provider link, `orgs.settings.integrations`), and a reset token as the mail stub received it (global keeps only its SHA-256, which was looked for too). The master pulled both feeds, every page, and the node API's other answers with its own node token (7 payloads, 1447 bytes), and the move's bundle was read from global while the master copied it, its sha256 equal to the one global recorded (738 documents in 11 collections, one person with who-they-are fields only, one sealed credential). None holds a secret or the shape of an argon2 or bcrypt hash, and each payload has the shape it must: a feed's items carry only their documented fields, the bundle's `users` carry no `password` or `oauthProviders`, its `orgs` no `settings.integrations`. Controls: the scanner found every secret and both hash shapes in a text made of them, on both sides, and each feed and the bundle carried a sealed credential, so a clean scan is not for want of anything to find. Before the lane the new verbs and the scanner ran against real global code: the real `writeMoveBundle` on the planted org (731 documents, 0 hits, the planted tokens shown to be in the source). Not covered: the uplink's own frames (welcome, entitlements, acks), which no store feeds. No defect in lgr; the one finding was the harness's own: its first fixtures looked like secrets to GitGuardian, and are words now |
| T-4 `idp` | done 2026-11-21 | lgr-deploy#118. 15 PASS, 1 NA, 0 FAIL in 52 minutes on the same lane and TEST build (lgr `c57cf0e6`). The first half of AC 24 (FR-20.39, Sign in with LGR), finished the way the desktop finishes it (`lgr://login`), with no browser: global-eph's authorize page offered the run admin the moved org on that server, and the master's sign-in page offered Sign in with LGR as that node. A code issued for an S256 challenge, redeemed on the master with its verifier 2.2 s after it was asked for, opened the master's own session for the same person and membership in the moved org, and that session read the org. Controls: the same code again, a code with another code's verifier, that code then with its own (a mismatch spends a code) and a code sent back to another address were each refused 401 `invalid_grant` with no token, and the result names every control that lets a code through. The master is made ready (the API, a console session, its sign-in page) BEFORE any code is asked for, because a code lives 60 s: the first run asked first and redeemed the codes 62 s old, and every one was refused. That was the harness's only defect; none in lgr. Not covered: the button in a browser, with the authorize page's own script (the `e2e` half), and a scan of global's answer to a redeem, which in the code is an assertion of `sub`, `email` and `tv` and nothing else |
| T-4 `idp-browser` | done 2026-11-23 | lgr-deploy#121. 16 PASS, 1 NA, 0 FAIL in 62 minutes on the same lane, from a TEST build of #908 (lgr `47c6b4fe`). The second half of AC 24 (FR-20.39, Sign in with LGR): the button pressed in the master's own headless browser (the package's Chrome for Testing, driven over the DevTools protocol), so global-eph's authorize page runs its own script. Opened by the console's link, the master's sign-in page offered the button; it sent the tab to global-eph's authorize page for that node and the console's callback, with an S256 challenge and a state, and the tab signed in there as the run admin. Cancel came back to the callback, which said the sign-in was cancelled and redeemed nothing. Continue redeemed the code once (200) with the verifier that tab kept, and the tab went on into the app with the master's own session for the same person and membership in the moved org, which read it. The callback's address opened in another tab redeemed nothing. **The first run found a defect in lgr** (#908): the setup console's session cookie is `SameSite=Strict`, a browser withholds it from a navigation another site started, and global's redirect back is one. Both buttons ended on 403 "Setup needs its link", and a reload kept the cross-site start. The console now answers that one request (a `GET` of `/auth/idp/callback`, cross-site, top-level, no session) with a page that asks for the same address again from its own origin, at most once per state; nothing reaches the API without the session. `idp` could not see it: it finishes the way the desktop does (`lgr://login`), which never crosses the console. The same runs found why `relink` took 274–275 s: every `sudo` on the harness's guests waited 15 s for the guest's own host name (lgr-deploy#123); global-eph saw the uplink connect again 0.2 s after the service started. With that fixed, `relink` took 34 s, and the faster restarts **found a second defect in lgr** (#914): a graceful stop kept its scheduler leases, so the process after a restart skipped each `one` job until its lease lapsed. A master restarted seconds after a move's flip kept the org frozen for a minute (`link-control`: its writes answered 409). A clock put 30 days ahead and back, each step followed at once by a restart, held the outbox off for those 30 days (`outbox-30d`: no mail). Runs 1 and 2 had passed both only because each `sudo` took 15 s. The stop now gives its leases back (#914, merged). With a TEST build of it the lane ran 16 PASS, 1 NA, 0 FAIL in 13 minutes, and the master took the org 1.9 s after the relink's restart (61.6 s before). That run's `outbox-30d` pass did not count: the harness's restore raced timesyncd, which put the clock 30 days ahead again, so the server restarted on the skewed clock. lgr-deploy#123's second commit makes the restore hold and say so ("the clock stayed back"). Run 5, with both fixes: 16 PASS, 1 NA, 0 FAIL in 12 minutes, both restores held, and each queued mail reached the stub once within 10 s of the line coming back (run 3: none after 1204 s). Seen meanwhile on global-eph: an audited action in an org homed elsewhere could not be written to that org's audit log there, so each was logged and counted as an audit write failure while the action succeeded. Decided 2026-11-23 and fixed by #922: global keeps such an entry for itself (`GlobalAuditEntry`, node state, never in the org's trail, which a move back compares with the server's), and its audit page reads both; proven on the lane 2026-11-24 (`global-audit`, below). Also decided then, and documented by #922 rather than changed: a process that dies without a graceful stop still keeps its leases until they lapse, and a lease taken by a clock that was ahead lapses that much later. There is no takeover, because a process cannot tell a dead holder from a slow one or one with a wrong clock. Not covered: browsers other than Chromium |
| T-4 `global-audit` | done 2026-11-24 | lgr-deploy#127. 17 PASS, 1 NA, 0 FAIL in 12 minutes on the same lane, from a TEST build of lgr `12b68b6e` (master, with #922 and with #919's move of the API package) and global-eph built from the same commit. The field proof of #922 (FR-29.21 with FR-20.4), as a check the lane now makes on every run, read from global-eph alone after the others. Global-eph failed no audit write over the run, and kept 25 entries of its own about the org homed on the master (`global_audit_entries`): 22 sign-ins (each of the harness's calls signs the run admin in there, into the org, and so does `idp-browser`'s tab), 2 admin updates and 1 admin create. Each names the org's home when it was written: the master (21), or global while the move froze the org (`freezing`, 4). None of global's own entries is in the org's trail there, the master's mirror that a move back compares by count and hash. Its process counted 26 kept, the 25 and the check's own sign-in. Before #922 each such write was logged as an audit write failure (8 in one earlier run's `idp-browser` alone). The check fails, naming what it found, on a failed write (counted from global's own log), an image older than #922, nothing kept, an entry of global's own in the trail, a restart of global during the run (its count would then not be the run's), or a home that is neither the master nor global; the harness's self-test makes each of those happen. The lane's other checks pass on master after #919 too |
| T-4 `version-skew` | done 2026-11-25 | lgr-deploy#128 (the check) with lgr#945 (a TEST build also trusts the update keys its lane names, in the root-owned `update/test-update-keys.json`), and lgr#949, the defect its first run found. On the linked shop, between the move and the relink, global-eph signs a second TEST build with keys made for the run and offers it, its minimum raised to it; its stubs answer for GitHub (`up --release`), because global reads a server release from `api.github.com` alone. The master stays linked and says `outdated` on both sockets, and a contact made there stays off global for 120 s while global's mirror state stands still. After a restart of the supervisor the helper fetches the bundle through global and refuses it with no lane keys installed; with them it switches, and the new version is confirmed as the last known good. Both sockets come back not outdated, global's health frame names the new version, and the held contact reaches global. Run 1 (TEST builds of `445cce99`, 0.1.13 and a scratch 0.1.913) stopped at the download: the helper asked for global's offer with the node token and downloaded the bundle with none, and every `/api/node/v1` route refuses that (401). No master up to server-v0.1.12 could take global's offer. lgr#949 fixed it, and run 2 on its builds passed `version-skew`: outdated within 9 s of the offer, the switch confirmed 135 s after the restart that woke the helper. Run 2's one failure was the lane's own read of the move's bundle, once a second from the host, which missed a 40 KB bundle; lgr-deploy#129 reads it inside global's container. Run 3 (with an earlier cut of that fix) and run 4 (lgr-deploy#129 as merged): 18 PASS, 1 NA (`signature`, a TEST build), 0 FAIL each, and `version-skew` passed in both (run 4: outdated within 1 s, the switch confirmed 136 s after the restart). ⚠ The helper that runs is the master's last known good version's, so a master on server-v0.1.12 or older must be moved past #949 by hand once (its package's upgrade, or `lgr-server update apply`). Run 5 (2026-11-27) proved lgr#965. Until then the update helper never had the CA the server's service names (`LGR_SERVER_EXTRA_CA`), so a master behind a TLS-inspecting proxy could not update, and the lane had handed the helper's unit the CA itself. lgr#966 makes the helper also trust the CA the service's own configuration names (systemd's `Environment=` and `EnvironmentFile=`, or the Windows service's `Environment` value), read from the OS, never from the supervisor. lgr-deploy#132 names the run's CA on the service alone and requires the helper's own log to say it trusted that one (`ca=service`). On TEST builds of lgr#966: 18 PASS, 1 NA, 0 FAIL. Found on the way: lgr#952 (the supervisor says `installing` whatever the helper did, which holds the night restart), fixed in lgr#963. Not asked: AC 61's tunnel half, which needs the test domain |
| T-4 the linked till: `wan-cut-day`, the PIN half of AC 24, the tills' half of AC 53 | done 2026-11-27 | lgr-deploy#135. 24 PASS, 1 NA, 0 FAIL in 23 minutes on `shop-ubuntu-linked`, from the TEST builds of #966 (lgr `491c0174`, the master) and of `ba23d5da` (global-eph), with a Windows 11 till beside the master on LGR Desktop 0.1.14 from its MSI. The till pairs with the master by its code and six words, the master's CA pinned (`pair`); shows the master's own app in its window through the shell's proxy, the moved org's admin signed in (`master-app`); and holds a simulated Eltrade on its serial port, assigned from its window, which the master calls held by the till, with a card sale and the close's Z report printed on it (`bridge-lan`). **`wan-cut-day` (AC 17) on the linked shop:** under the WAN cut the till ran the shop's day (two receipts, two invoices one after the other, a cash sale, a goods receipt and the day's Z report), while the cut dropped what the till and the master sent out (163 and 29 packets), and a public address and the shop's DNS gave the till no answer; `no-external-wait` counted 13 business requests under the cut, the slowest without a print 23 ms. **The PIN half of AC 24:** under the cut the master offered the till its PIN pad, and the moved org's admin signed in on it with their operator code and PIN, in a PIN session of the moved org that reaches the till's fiscal devices (200) and not the invoices (403 `pin_session_scope`); the PIN had reached the master 21 s after global-eph set it. **The tills' half of AC 53:** with the master revoked on global-eph, the till sold under its own key and printed a new receipt, and the day closed with its Z report (closure 14 → 15). The NA is the TEST build's signature (unsigned by design, #883). |
| #785, a T-3 finding: two dense soak trials | run 2026-11-27: no step at day 6 or day 8 | `soak785c`, a TEST build of master `ba23d5da` (server 0.1.13 with #927, #928 and #954, the request log on), and `soak785d`, the published 0.1.12 (the build that stepped at day 6 in the second window), the same in all else: one server life on an air-gapped Windows 11 master, two tills on desktop 0.1.14, the windows' data per trading day in a twelfth of the time (a 20-minute day, a sale every 5 s per till), 12 days, 5,730 and 5,733 sales, all printed. The API's share of a core stayed at 2.0 to 2.6 % on master and 2.2 to 2.7 % on 0.1.12, with no step at the opens of days 6 and 8. Both rose about a third of a percent of a core across day 4's open and kept it, next to a disturbance on both guests 64 minutes after the first open that the server did not cause (mongod's writes waited on the journal, and one guest's free disk fell by 617 MB); processor totals cannot say whether that rise is the server's work or the guest's. On 0.1.12 each sale examined about two documents for every invoice held (505 on day 1, 11,710 on day 12), on master 56 to 74 (#927). What grows on master is #929's covered number scan (keys examined per sale 295 → 5,837; `POST /invoices/:id/send` 34 → 120 ms). The supervisor's memory (#784): master 4.7 → 5.4 MB (0.22 MB/h), 0.1.12 5.5 → 5.5 MB (0.08 MB/h), at twelve times the windows' request rate against the windows' 0.18 MB/h at 1×, so that rise does not follow the request rate. Each lane failed only `soak-logs` (about 260 MB of logs a day at that density). A dense day does not compress the clock: #784's 72 h run (2026-11-29) is the next chance, with the request log, the mongod watch and each process's user and kernel time (lgr-deploy#136). Details: #785's comment of 11-27. |
| T-4 `desktop-update-offline` | done 2026-11-27 | lgr-deploy#137. 25 PASS, 1 NA, 0 FAIL in 33 minutes on `shop-ubuntu-linked`, from the TEST builds of #966 (lgr `491c0174`, the master) and of `ba23d5da` (global-eph). FR-20.56: a till updates from its master with the shop's line cut. **N-1 and N:** the till installs desktop 0.1.13's per-user installer in place of N's MSI, as the till's user (not elevated), with its own automatic update off; an MSI install is per machine and updated by IT, never by itself. Global-eph offers 0.1.14's per-user installer and its updater signature as published (`global-eph.sh offer-desktop`). Nothing is signed for the check: the till verifies the file against the key built into it and the installer against the release's publisher, so only the published release installs. **Before the cut,** the master kept 0.1.14 whole for its tills: 2 of 2 files, the updater's bytes as published. **Under the cut** the till checked, and its master offered 0.1.14. Install deferred seven times on a busy till (it had printed within its busy window) and went through at the eighth press, 7 min 16 s after the check. The shell verified the installer with no line out (minisign and Authenticode) and handed over to it. **On N:** 0.1.14 started 3 s later, a new process still paired with its master, its start counted good (`update-state.json`: `lastKnownGood` 0.1.14), its automatic update still off, and reaching nothing outside. The harness started it again with its port and opened its window on the master. **The master's word:** its request log (#954) from the cut to its lift holds the update served once and the file once, 200 each. The till's checks after it (`wan-cut-day`, `no-external-wait`, `pin-offline`, `revoke-continues`) ran on 0.1.14 and passed. The NA is the TEST build's signature (#883). Found: #976, a deferred press says the update "will install shortly", and on a till with its automatic update off nothing installs it; nor does the till's log record that deferral. Also lgr-deploy#138: comments only, the rest of #135's review. |
| T-4 the tunnel at Full | done 2026-12-02 | lgr-deploy#140, on `shop-ubuntu-linked`: `tunnel` (the org's address asked for, approved, and answering from the master), `ingress-tunnel` (`ingress-control` through that address), `cred-tunnel`, `tunnel-control`, and the tunnel half of `version-skew`. Its first run, on 2026-11-28 from the TEST builds of the master at 0.1.13 and of `ba23d5da` (global-eph), scored 25 PASS, 1 NA, 4 FAIL: `tunnel` got the master's own 502 `setup_incomplete` through the address, and the three checks after it were not asked. That is FR-20.18 as designed, since an open setup's tunnel carries nothing: the lane registers its master from the command and gives it its org by a move, so it never finished setup. lgr-deploy#146 finishes setup on the console for the tunnel's asks, as an operator does, and opens it again after them, and the lane's self-test now holds it to both rules. The second run (2026-12-02, same builds) reached Finish and got 409 `org_first`. The lane had pressed it while the master's move worker still held the moved org as frozen, and the console counts only an org whose home here is active (lgr-deploy#150). lgr-deploy#151 makes `linked-finish` wait until the console lists the org, as its page does for an operator. The third run (2026-12-02, lgr-deploy `cb44070`) waited 6 s for it and scored 29 PASS, 1 NA (the TEST build's signature), 0 FAIL. The address answers from the master within 0 s. Through it, the stamps a client writes never reach the API, and the local and lgrai.app passwords are refused. At Control it answers like no address (404 `address_unknown`, FR-20.54). While the master is outdated it answers 503 `address_offline`, and from the master again once it has updated. The approval answers 500 on global-eph, which cannot reach public DNS, so the lane makes the address active by hand; #1005 asks for a refusal that says why |
| T-4 the test domain | waits | The test domain with its certificate and DNS, which the owner deferred. `mirror-latency`, `catalog-flood`, `chaos`, `split-docs` and `capture` … `supto-hold` run at Full and belong to T-6 |
| P1-1 the supervisor, `lgr-server` | done 2026-10-24 | #198. `packages/server` (Rust 1.98) runs the API from the package. The API's environment is built, never inherited. Backoff is 2 s to 60 s, and exits 7 and 8 are never retried. Each child gets a Job Object (Windows) or its own session (Unix). The control channel is `\\.\pipe\lgr-server` or `/run/lgr-server/control.sock`. It registers as a service on all three OSes (Windows: `LGRServer` as `NT SERVICE\LGRServer`), with the FR-20.14 data directory readable only by the service and administrators |
| P1-2 `mongod` under the supervisor, preflight | mostly done 2026-10-24 | #199. A private single-node replica set on 127.0.0.1:27118 with a keyfile and generated users. The first boot is crash-safe; users the keys do not open are a refusal (exit 8), never a reset. The FR-20.13 machine check runs before anything starts. The FR-20.23 stop takes the API first and `mongod` last, through its own `shutdown` command. End to end on Windows from a clean data directory: healthy in 2.5 s, `restart mongod` back in 560 ms. Linux CI found that the runner's `/tmp` is tmpfs (which preflight rightly refuses), and that mongodb-memory-server never downloaded to the cached path, so CI's mongod cache had never saved (now `MONGOMS_DOWNLOAD_DIR`). Open: `mongod.lock` (pinned binaries), the replicated collections (they need P3-1's metadata), the oplog window on the status page, the FCV routine (not needed while every package carries mongod 7.0; #368 fails the PR that pins another major, and says what to build: never raise the FCV while an update is watched, raise it once confirmed, refuse a bundle more than one major ahead of the data) |
| P1-3a the API behind the supervisor | done 2026-10-25 | #200, deployed `v20261025-77127044e293` (prod field test: cookies 17/17, FR-20 smoke 11/11). `portal-api/src/front/`: with `LGR_FRONT_SECRET` the API answers the supervisor alone: front secret, `Host` list (IP literals and `localhost` pass: rebinding uses a name), source stamp. On every master: `/internal/*` and `/api/setup/*` are 404 over HTTP, org creation is console-only, and a LAN request needs a paired desktop's token (re-read through its row). `clientIp` takes the stamp only. A control socket (HTTP over AF_UNIX: `GET /status`, `POST /stop`) and one graceful stop for SIGTERM, SIGINT and the socket, which waits for a receipt in flight (`fiscal/in-flight.ts`: a counted view of every printer, and each sale or storno one operation). ⚠ Bun 1.4.4 on Windows serves HTTP on an AF_UNIX path but not on a named pipe. Inert on lgrai.app except SIGTERM, which now waits up to 25 s for in-flight work |
| P1-3b-d the supervisor's front, LAN TLS, egress | done 2026-10-25 | #201. The per-boot front (secret, loopback port, control socket, names); the API stopped through its socket; hyper ingresses that strip the client's `X-LGR-*` and stamp their own, WebSocket upgrades as byte pipes; the setup console (`lgr-server setup-token`, token → `HttpOnly` cookie, closes at `setup-complete`); the LAN ingress over TLS on the master's own CA (rcgen, rustls, ring; leaf re-issued on a DHCP change); the egress (CONNECT on loopback with a per-boot credential, `EGRESS_PROXY` / WinHTTP / WPAD / PAC upstream, the OS roots as `NODE_EXTRA_CA_CERTS`). End to end on Windows, 28/28: the API's own call to GitHub left through the egress and a stand-in corporate proxy. Open: Negotiate proxy authentication, and PAC off Windows |
| P1-10a no unverified clock reaches a fiscal device | done 2026-10-25 | #202, deployed `v20261025-ab205e4f43dd`: the new pod verified its clock against Cloudflare at once (+841 ms, ±24 ms), and the outgoing pod ran P1-3a's graceful stop for the first time ("Stopping gracefully" on SIGTERM → "Stopped" in 7 ms); cookies 17/17, FR-20 smoke 11/11. Found on prod right after #200's deploy: the time check asked worldtimeapi.org over plain HTTP, which now resets every connection (from the pod and from mars), and it reported drift 0 on failure, so every check "passed" and the 6-hourly sync set every device anyway. Now `fiscal/clock.ts` reads HTTPS sources (Cloudflare's trace to the ms, Google's `Date`), and *unknown* is never 0. A device is set only when the clock was verified within 24 h of MONOTONIC time, was off by ≤ 2 min and has not jumped since, and when the device's own clock would move ≤ 2 min. Otherwise `POST /fiscal/device/:id/sync-time` answers 409, and sets the clock on `confirm` (audit-logged). AC 58. Open: FR-20.49's 2-hour device rule (P1-10b) |
| P1-6a pairing, master side | done 2026-10-25 | #204, deployed `v20261025-4fed2a22f1f9` (cookies 17/17, FR-20 smoke 11/11; inert on lgrai.app, where a code still names the request origin and carries no pin). A code minted on a master names its LAN (`LGR_LAN_URL`, the default route's source address: a Hyper-V switch sorts first otherwise), pins its CA (`&fp=sha256:<base64url SPKI>`) and comes with six BIP-39 words (66 bits) for a typed code. The LAN ingress serves `/__lgr/ca.pem`. Found by its end-to-end test: **a master could write nothing**. It had no node identity (now `master-<16 base32>` in `state/node.json`, forced into the API as `LGR_NODE_ID`, never changed), and a new org was global's (now `homeNewOrg()` in the three org creators). End to end on Windows 13/13 |
| P1-6b the shell trusts a master by its pin | done 2026-10-25 | #205 (desktop shell; nothing to deploy on lgrai.app). `trust.rs`: one client per server for enrollment, tokens, `/self`, the manifest, presence, the bridge and the updater (through `configure_client`). lgrai.app keeps native-tls, the OS store and the system proxy; a paired master gets rustls with its CA alone, no proxy, and `X-LGR-Desktop-Token` on every request and upgrade. Pairing: `probe_server` reads `/__lgr/ca.pem` unverified, `enroll_desktop` fetches it again and checks it against the link's `fp` or the six words a person ticked (`trust::confirm`), and the onboarding refuses a mismatch with no override. ⚠ A pin applies only to a name no public CA can certify, or a deep link plus a LAN MITM would pin lgrai.app's own name to an attacker's CA. Found: the bridge's read-timeout match fell to `_ => {}` for rustls (a loop blocked for ever), and the Rust and TS URL rules disagreed about loopback (one shared table now). End to end against a real master 11/11 (scratch keystore); onboarding in Chrome with a mocked shell 19/19 |
| P1-6c the window reaches a master through a loopback proxy | done 2026-10-25 | #206 (desktop shell; nothing to deploy on lgrai.app). `proxy.rs`: `lgr-web` loads `http://127.0.0.1:<settings.proxyPort>`, forwarded over the pin with the desktop's token. Only the window gets in: exact `Host`, a per-launch `HttpOnly; SameSite=Strict` secret from `/__lgr/boot#<secret>` (never forwarded or logged), `Origin` checked. One upstream connection per request. `settings.webServer` clears the window's storage on a re-point (an empty value clears nothing, so an update signs no till out). A master never opens in the system browser. FR-20.33's unreachable page names the shop server and, after 2 min, the paper receipt book. Found: Retry/Diagnostics on that page were refused on Windows. Proxy tests 12; end to end in Chrome against a real master 20/20 (sign-in, a WebSocket, a second app, a stranger refused, one token for the whole session) |
| P1-6d finding a master (DNS-SD) | done 2026-10-25 | #208 (desktop shell + supervisor; nothing to deploy on lgrai.app, and the supervisor does not run there). The supervisor advertises `_lgr-server._tcp` (`advert.rs`: TXT `v`, `node`, `fp`, `name`, `ip`; re-registered on a DHCP move, withdrawn with the ingresses; Windows `DnsServiceRegister`, `mdns-sd` elsewhere). The shell browses it (`discovery.rs`): the onboarding's "On this network" list (a server whose certificate is not the one advertised is refused), and "by identity, not by address": after 3 unreachable presence attempts it locates the pin's fingerprint, moves only where the pinned TLS proves it, and re-targets the proxy in place (same port, sessions kept). ⚠ Measured on Windows: it answers address queries for the machine's own name only, and with whichever interface the query arrived on (the WireGuard overlay's 100.65.0.5, not the LAN), hence `ip` in TXT. End to end 5/5 (found, then located after a "DHCP move"); onboarding 24/24 |
| P1-10b the two-hour device rule | done 2026-10-25 | #207, deployed `v20261025-bdc9df5ff5c3` (smoke 11/11, cookies 17/17, no errors in the pod; prod runs development mode, so only the device times changed). Прил. 29 т. 8 in SUPTO production mode: a NEW fiscal sale answers 409 `fiscal_device_unreached` when no device of the warehouse was reached in 2 h and none answers a status read now. `lastCommunicationAt` is kept by every command a device answers (it was written only at bridge registration, so a till printing all day read "not reached since 07:00"). ⚠ Found: `SUPTO_MODE=production` enforced nothing before this (a banner only); a fiscal sale with no device connected still completes without a receipt, which is §2.8's work. Unit 5, integration 7 (Eltrade simulator), POS/fiscal suites 148, unit 985 |
| P1-9 a master's own backups, EU-only off-site, read back | done 2026-10-25 | #209, deployed `v20261025-027f94cc3f57` (smoke 11/11, cookies pass, no warnings in the pod; on lgrai.app only FR-20.97's warning is new, and a `full` run's sidecar is now read back). **c:** every files sidecar is read back before a run counts (`verifyFilesSidecar`: each entry decoded and checksummed, each path one the restore accepts, the count, the bytes on disk hashed in the same pass), and two restore bugs found writing it: ⚠ each decompressed chunk was decoded on its own, so a Cyrillic letter split across chunks became U+FFFD and the file was restored under a name nothing points at (3 of 3000 `фактура-*.pdf` paths on a real zstd stream; `splitLines`), and the `backups/` refusal read the raw string (`./backups/x` passed; `restoreTarget` judges the resolved path, Windows rules included). **a:** on a master the nightly run is `full` and its files sidecar is org-rooted (the whole `<UPLOAD_DIR>/<orgId>/` tree, `backups/` aside, format `lgr-backup-files-2` so a `-1` reader refuses it; restore anchors at the header's root and never writes into `backups/`). `BACKUP_LOCAL_PATH` (second disk, USB, NAS): bundle + sidecar streamed, read back and re-hashed nightly, pruned by generations; an unplugged location is a failed destination, never a failed run, and is never created. Not sealed (it stays in the shop). **b (FR-20.97):** a master sends off-site only to object storage NAMED EU (`s3InEu`: an `eu`/`eu-*` label, or a Hetzner, Scaleway or OVH EU site) or attested (`BACKUP_S3_EU=true`), and to Drive only with `BACKUP_GOOGLE_DRIVE_EU=true`; otherwise `skipped`, before any network call. ⚠ The cloud is told, not stopped: enforcing it there would stop prod's off-site backups until a region is attested, and that is the owner's call (§2.8). Integration 7, unit 35 (sidecar 19, residency 16); backup/archive/digest 295, unit 1020 |
| P1-5 till PINs on a master | done 2026-10-25 | #212 (a: the server, b: the UI), deployed `v20261025-13388160518a` (every `/api/auth/local` route 404 on lgrai.app, the POS, PIN and account pages served, a demo admin's session unchanged; smoke, cookies and the S-29 read rules pass). With it, #213: `md-to-pdf` stays out of the server package, whose `require.resolve("highlight.js")` Bun.build sometimes compiled to the CI runner's absolute path, the cause of the reproducibility flake (#211 made the check name it). Operator code + PIN (6–12 digits, no runs or repeats) at a desktop paired with the master, on the LAN ingress (the desktop's org is the org signed in to) or the console; never the tunnel, and every `/api/auth/local` route is 404 off a master. `local_credentials` (argon2id, `tvAtSet`) is node state, never in a bundle and never on the Identity; set by its person with the password; a `tokenVersion` bump invalidates it. Backs off, never locks (trap 32): 3 free, then 1 s doubling to 60 s, per person and per desktop, 429 + `Retry-After`. ⚠ A PIN session (`amr: ['pin']`, 12 h) reaches the till only, `admin` included (`pinScopeRefusal`): the POS routes, `me`/`logout`, the PIN pad; never `/auth/switch`. Found while designing it: **S-29**, reads checked no role permission (any member read payroll, ledgers, the audit trail); fixed and deployed `v20261025-b4806bf98654` first, since the PIN's scope rests on it. **b:** pos-ui opens on a PIN pad when a tab has no session where a PIN is offered (and from "Switch operator"), and the account page has a Till PIN card on a master; plain `fetch`, since the shared client's 401 recovery would sign the tab out. AC 64's Air-gapped half tested: an admin creates, renames and resets a person locally. Integration 13, unit 6, affected suites 1466; end to end in headless Chrome 14/14 (the API as a master behind a proxy stamping the supervisor's and the desktop's headers) |
| P1-5c a linked master refuses person edits (FR-20.42) | done 2026-10-25 | #232, deployed `v20261025-194eb2eb4d2f`: the part of P1-5 that #212 did not take. On a master registered with lgrai.app (the supervisor keeps `state/node-token.json`, expired or not: a master in an outage is still linked), an admin's edit of a person's name, email or password (`applyAdminIdentityEdit`), the person's own password change, and a forgotten password's request and reset answer 409 `edit_on_lgrai`; the admin still manages the membership (role, permissions, operator code). `/auth/me` names the lgrai.app to go to (`identity.manageOn`) and the account page links there instead of a form that would be refused. An Air-gapped master keeps today's behaviour (FR-20.41). On lgrai.app 4/4: `manageOn` is null there, and a wrong current password (403) and a bad reset link (400) are refused as before, never as linked. Smokes pass. Not yet: creating a person or inviting one on a linked master (plan A.6.8, with the move) |
| P1-4 certificates: rotation | done 2026-10-25 | #214, deployed `v20261025-ec049784a5e4` (nothing changes on lgrai.app: `/__lgr/ca.json` is 404 there, `currentLan` reads no state file; smoke, cookies and the S-29 read rules pass). The CA and leaf, their SAN refresh and the fingerprint over IPC and DNS-SD were P1-3c, P1-6a and P1-6d. Now the rotation, announced a week ahead: `lgr-server ca rotate` (`--in`) serves the next CA beside the current one at `/__lgr/ca.json`; a paired desktop reads it hourly through the pinned TLS (`trust::follow`: learn, promote, or `Unknown`) and its proxy re-trusts in place; `switch_if_due` moves the server certificate at the due time, resumably (`switching` marked before a file moves, finished at start BEFORE the CA is read). `state/lan.json` lets pairing codes follow a rotation or a DHCP move without an API restart (a DHCP move used to leave codes naming the old address). End to end on Windows against a real `lgr-server` 13/13. Open: `keys/journal-hw` and the restore lock wait for P3-1's journal |
| P1-7 the server packages | done 2026-10-25 | #226 (merged; packaging, nothing to deploy). `.github/workflows/server-release.yml` builds what a shop installs (`docs/guides/server-install.md`): a per-machine **MSI** (WiX v3: a deferred `service install --no-start` custom action, ServiceControl starts it, a program firewall rule on every profile, local subnet only), a **.deb** (nfpm: the systemd unit, a postinst that never starts anything) and a **tarball**, from a home `scripts/assemble-server-home.ts` lays out. Bun 1.4.4 (baseline) and mongod 7.0.30 (global's) are pinned by their vendors' sha256 (`packages/server/runtime.lock.json`); the VC++ runtime ships app-local. Signed like roomlerd: roomler's `sign-windows` (G ROX LTD, Azure Trusted Signing) on `lgr-server.exe` before the MSI is built and on the MSI after, roomler's release GPG key on every asset, SLSA provenance; a `server-v*` tag publishes a prerelease. CI installs each before it ships: the MSI on the runner (the service account, files, firewall rule, the API up, a clean uninstall that keeps the data), the .deb in Ubuntu 22.04 and 24.04 containers (every library resolves, the supervisor runs as `lgr`). A signed dispatch on master (run 40202336508, not published) proved the signing: `lgr-server.exe` and `lgr-server-0.1.0-x86_64-pc-windows-msvc.msi` signed through Azure and verified strictly as publisher G ROX LTD, and the .deb and tarball built and installed (the GPG `.asc` step runs only when publishing, with the desktop releases' secrets). Not yet: rpm, arm64, `versions/current`, Compose, macOS |
| P1-8a lgrai.app offers masters their server updates | done 2026-10-25 | #235, deployed `v20261025-b05f70a980af`. The release (`server-release.yml`) publishes an **update bundle** per target beside the MSI, the .deb and the tarball: the whole home under one top-level directory (`.zip` on Windows, made with Windows' own bsdtar, the tarball on Linux). Each carries a minisign `.sig` with the desktop updater's key (already in the `release` environment), checked in the workflow against the `updater.pub` a master's package carries, and a GPG `.asc`. Signing moved into its own `sign` job, which runs on a tag or any dispatch, so a dispatch proves the keys before a tag needs them. lgrai.app: `GET /api/node/v1/server-release` (node token) names the version a human promoted (`SERVER_RELEASE_VERSION`; a prerelease counts, the promotion is the gate) and per target its bundle with the `.sig`, `.asc` and sha256 inline. A target missing any is left out, none is 204, GitHub trouble 502 and never cached. `GET /api/node/v1/server-release/<v>/<bundle>` streams that version's bundles and nothing else. `github-release.ts` is the lookup and streaming both release kinds share. Not a trust boundary: a master checks every byte against keys in its own package. On lgrai.app 7/7 with nothing promoted: anonymous 401 on both routes, a stand-in master of the demo org 204 and no bundle streamed (404); the stand-in was removed. A signed dispatch on master (run 40213294187, not published) proved the `sign` job: both bundles minisigned and verified against `updater.pub`, the four packages GPG-signed and verified, the exe and the MSI signed by G ROX LTD; the same files then verified in the supervisor's own Rust checks (P1-8c), which also showed the release .asc is roomler's pinned subkey 5DB8221F… |
| P1-8b versioned installs, rolled back from disk | done 2026-10-25 | #236 (merged; supervisor and packages, nothing to deploy on lgrai.app). One directory per version under the install root (`versions/<v>/`), made only by `lgr-server update install-bundle`: the bundle unpacked with the OS's own tar beside `versions/`, checked against its `HOME.json` (name, target, version, every file and byte, no link out) and renamed into place. The MSI and the .deb carry a bootstrap and the bundle under `installer/` and run that command, so neither Windows Installer nor dpkg ever owns or deletes a version; the MSI's rollback runs `update undo`. Pointers: `LGRServer`'s image path or `/opt/lgr-server/current`; the helper (`LGRServerUpdate`, LocalSystem, delayed-auto; `lgr-server-update.service`, root, pulled in by every start of the service) runs the last known good version, never the attempt; the Windows firewall rule follows the service's exe (netsh). `update/state.json` (SYSTEM's or root's): current, last known good, previous, the attempt (written before the pointer moves), failures. The helper confirms after 5 clean minutes by the supervisor's own account and goes back, from disk and offline, on 3 restarts in 10 minutes, 3 minutes down, or nothing clean by 20; a failed version is never switched to again; two versions kept. The service account may start the helper and nothing more (its SDDL grants `NT SERVICE\LGRServer` RP+LC, the service SID computed), and the helper reads nothing it acts on from the data directory (AC 59). Proven by `server-release.yml`'s lanes on the Windows runner (the real MSI and SCM) and under the Linux runner's systemd: install, an update the helper confirmed, a broken one (its `server.js` throws) switched back from by itself and refused when installed again, an uninstall that kept the data. The first lane run found the helper dying at its first health check (a tokio timer built outside its runtime), fixed and tested, and the sign job publishing the API's `server-manifest.json` as an asset, fixed |
| P1-8c a master updates itself, verified, at night | done 2026-10-25 | #237 (merged; supervisor only, nothing to deploy on lgrai.app). The supervisor decides WHEN (`updates.rs`): every 5 minutes, the offer every hour; a version newer than the running `HOME.json` that has not failed here installs only inside `UPDATE_WINDOW` (22:00–06:00 by default, the machine's own clock and zone), with no POS session open and no fiscal command in flight by the API's own account (one that cannot say is busy), and not within 10 minutes of a LAN address change. Then it wakes the helper (StartService, the service account's one right; the file `lgr-server-update.path` watches). Seven windows kept out by open tills raise the alarm (status, health frame, log); nothing is forced. `UPDATE_AUTO=off` is the kill switch. The helper decides WHAT: it asks the supervisor (IPC `update-context`) for the gate, a node token and its egress, and fetches the offer ITSELF through that egress (D-15); the bundle into `update/staging/`, capped at the offered size, then its sha256, minisign (prehashed only) against the updater key the binary carries, on Linux the release GPG key (roomler's subkey `5DB8221F…`, pinned; `pgp.rs` ported from roomlerd, MPL-2.0 header kept), unpacked, on Windows WinVerifyTrust on the version's exe and a signer named exactly `G ROX LTD`, the version read from inside the bytes and equal to the offer's, the gate asked again, and the switch watched as P1-8b's. Air-gapped: `lgr-server update apply <bundle> --sig [--asc]`, the same checks on a copy in staging. Nothing the supervisor says decides what is installed. Proven against the first signed release run (40213294187) in `--ignored` tests: the real zip and tarball minisign signatures verify and a flipped byte does not, the real exe is signed by exactly G ROX LTD, the real `.asc` of the tarball and of the MSI verify against the pinned subkey |
| P1-8d a backup before every switch | done 2026-10-25 | #238, deployed `v20261025-6668e46137af` (nothing changes on lgrai.app: the control socket exists only behind a supervisor). This completes FR-20.20's order on a master: a backup, then migrations, then the health check. The API's control socket answers `POST /backup` (the front secret only, never on the front, and with no idle limit for that one request, since Bun cuts a connection idle for 10 s). `pre-update-backup.service.ts` backs up every org homed here, rows only (`variant: 'data'`, what a migration changes), under a claim and file name of its own (`pre-update-<stamp>`) so it never takes or overwrites a night's, written where every backup goes (PV, local copy, off-site), and mailed to nobody (`runBackupForOrg` gains `mail: false`). The supervisor relays it (IPC `backup-now`, a 2-hour limit); `lgr-server backup now` is the same by hand. The helper asks for it after the download is verified and the gate asked again, just before the attempt is recorded, so the OLD version, which is known to work, backs up what the new one will migrate. ⚠ No backup, no switch: the version stays installed for a later chance. `update apply` does the same unless `--no-backup`. Both upgrade lanes in `server-release.yml` run `backup now` through the real supervisor and API (the MSI on the Windows runner, the .deb under systemd) |
| P1-8e lgrai.app shows a master's update and its alarm | done 2026-10-25 | #239, deployed `v20261025-6668e46137af`. The global half of FR-20.20's alarm: the health frame's `update` (P1-8c) was dropped by `sanitizeHealth`, which keeps it now in known shapes only (a known state, versions spelled as a release names them, the reason clamped to 160 characters, the blocked-window count, the alarm). The org's Servers page and the sys-admin Nodes page show an update installing, one waiting and why, and in red "kept out by open tills for N nights" (×4 locales). On lgrai.app 6/6: a stand-in master of the demo org sent a deferred update with its alarm, a 300-character reason and an unknown field; the Servers list showed it with the reason clamped and the unknown field gone; the stand-in was revoked and its row removed. Smoke 11/11, reads, cookies 17/17 and PINs 10/10 pass |
| P2-1 node registry on global | done 2026-10-25 | #216, deployed `v20261025-eba7222b2d0d`. On lgrai.app a stand-in master registered for the demo acme-corp through the real ingress (the https audience behind the TLS proxy), authenticated, read itself and was revoked: 16/16, its row removed after; the Servers page in headless Chrome 7/7; smoke, cookies, reads and PINs pass. `ServerNode` (`nodes`, keyed by the master's own `master-<16 base32>` id) and `NodeEnrollment*`/`NodeAssertion`. The Servers page mints a 10-minute code; `POST /api/node/v1/enroll` takes it with the master's id, installation id, Ed25519 key and a `proof` signed by that key (`aud` the enroll URL, replay-proof `jti`), so a node row always names a key somebody holds and a second org joins a node only through it. `/api/node/v1/token` trades assertions for 15-minute tokens signed with `NODE_TOKEN_SECRET` (required on global only, empty on a master; sealed in `lgr-secret`, lgr-deploy 7d7d29a). `NodeAuth` denies by default and re-reads the row. Codes and key uses are claimed by conditional updates (one winner of a race; the desktops count after the fact). Revocation is per org (one org never cuts another's server off; revoked with its last org). ⚠ `GLOBAL_STATE_WRITES` is the home gate's one exception: these routes write global's registry, never org data, so an org revokes its master while that master is its home. Ephemeral keys gated by `Org.settings.node.ephemeralKeysEnabled`, reaped after 24 h of silence. Every node route is 404 on a master. Integration 23, full suite 2764. Found on the way: a desktop code enrolled every till that sent it at the same moment. #217 fixed it and is deployed in `v20261025-c46197407fe0`; on lgrai.app, three stand-in desktops raced one code: 200, 400, 400, one row. Open: the master's side (its key, the setup step), with P2-2 |
| P2-1b the master registers itself | done 2026-10-25 | #218 (merged; supervisor only, nothing to deploy on lgrai.app). `lgr-server register --code` (the service does the work; the key opens for it alone). `node_key.rs`: the Ed25519 node key in `keys/node.key`, DPAPI machine scope on Windows (own entropy), `0600` elsewhere; a key that does not open is a refusal, never a new key. `https.rs`: the supervisor's own HTTPS/1.1 JSON client on the machine's proxy rules and the OS trust store (the uplink grows from it). `register.rs`: installation id made once, enroll, then a token and `/self`; `state/registration.json`, shown by `lgr-server status`. End to end against PRODUCTION from a Windows machine 12/12: registered with lgrai.app for the demo acme-corp, listed there (windows, Control), the used code refused in global's words, revoked, row removed. Open: the setup console's code step |
| P2-2a the uplink, global's side | done 2026-10-25 | #219, deployed `v20261025-69cc420c611b`. `/api/node/v1/uplink?ch=interactive|bulk`, global only (`portal-api/src/websocket/uplink.ts`): first frame `hello` (node token, channel, `bootNonce`) within 10 s, `welcome` with each org's home, epoch, state and link level; pings every 30 s, 75 s silent → 4408; the row re-read every 30 s (4403 revoked, 4401 new key) plus an immediate notice on revocation. `node_presence` (unique per node and channel) is the clone check: the same `bootNonce` takes its place back (4409), a second LIVE one raises `clone-alarm` on both and `ServerNode.cloneAlarm` until re-registration; `isTrusted()` gates pages and the tunnel (P3). No infra change: nginx's `location /` carries upgrades and its 300 s read timeout holds on pings. Found: `cloneAlarm` as a nested path with an array defaulted to `{bootNonces: []}` on every node, so every hello read as an alarm. On lgrai.app 8/8 (through the real front, past a minute, a clone alarmed on both, 4403 at once), row removed |
| P2-2b the uplink, the supervisor's side | done 2026-10-25 | #220 (merged; supervisor only, nothing to deploy on lgrai.app). `packages/server/src/uplink.rs`, a task per channel: waits unregistered (woken by `register`), a token then the socket on `Https::connect` (the machine's proxy rules, the OS trust store), `hello` with the boot nonce, pings every 30 s, 75 s silent → replaced; 4403 stops the uplink until re-registration and never the shop, 4401 re-authenticates, else full jitter 1 s → 5 min; `clone-alarm` marks the channel suspended, in the log and `lgr-server status`. End to end against PRODUCTION from a Windows machine 13/13, a real clone included (a second supervisor on a copy of `state/` + `keys/`: both alarmed), revocation stops both while the API runs. Open: proxy authentication beyond Basic (Negotiate), Linux/macOS system proxy discovery, pacing |
| P2-3a health, master_outdated, All servers | done 2026-10-25 | #221, deployed `v20261025-02838743a246`. On lgrai.app: a stand-in master's health and live channel reached the Servers list, an old build was told `master_outdated` and stayed connected, the All-servers API refused anonymous (401) and an org admin (403): 9/9; a REAL supervisor's own health (version, free disk, the API up, both channels live) 7/7; rows removed. `health` every 60 s on the interactive socket (versions, uptime, children, free disk, the API's ok/posOpen/fiscalInFlight/clock trust), kept sanitised on `ServerNode.health` (known fields, bounded, undefined dropped, ≤ 1 per 20 s, never from bulk or a suspended socket). `master_outdated` below `NODE_MIN_MASTER_VERSION` or with no version: connected for the update, `isTrusted` false. The Servers page shows presence per channel, health and the clone alarm; `/api/admin/nodes` ("All servers") lists every master across orgs for the `BACKUP_SYS_ADMINS` allow-list, 404 on a master. Full suite 2785. Open: the licence (Q4) |
| P2-7 desktop updates through the master | done 2026-10-25 | #222, deployed `v20261025-59e807525cfe`. Global: `GET /api/node/v1/desktop-release` (node token) names the configured stable version, its servable files and the updater signature per platform; 204 until a release can be served (on lgrai.app, until `DESKTOP_RELEASE_GITHUB_TOKEN` is sealed). Supervisor (`desktop_releases.rs`, every 6 h and at registration): fetches the files it lacks from the public download endpoint into `<data>/desktop-releases/<v>/` through part-files capped at the listed size; `current.json` names a version only once it is whole; current and previous kept. The master's API answers its tills' `/update`, `latest-release` and downloads from there, linked on its LAN address, listed release files only, at their recorded size. Nothing in the chain is a trust boundary: each till verifies the updater signature itself. On lgrai.app: anonymous 401, a stand-in master 204 (no token yet), row removed. The release token it waited for is no longer needed: P2-7b |
| P2-3b the licence | done 2026-10-25 | #224, deployed `v20261025-ffe7eeced5c3`. Q4 confirmed as proposed. A licence is an EdDSA JWS signed with `LICENCE_SIGNING_KEY` (sealed, lgr-deploy 06f09c6) naming the org, the master and the paid-through date; masters verify with the keys built into the package (`config/src/licence-keys.json`, read by the API and the supervisor). Entitled: a paid Enterprise subscription (active or trialing; `past_due` is not renewed) or a sys-admin's pilot (`OrgLicence`, node state), the later date. Sent in `welcome` on the interactive socket and in `entitlements` frames (a 10-minute re-check, at once on the pod where a pilot changes, daily). Supervisor: `licence.rs` verifies and keeps `state/licences/<org>.jws` (this master's only, never an older `iat`), `lgr-server licence import`, the status lists them. Master API: from the org's first midnight after paid-through + 30 days (or after a 30-day evaluation with no licence), 402 `licence_expired` on opening a till session, a new invoice / proforma / cash sale, a new client order and the three converts; nothing else. ⚠ No shared hook reads a body (the Stripe webhook needs its raw one): `POST /invoices` asks in its handler, after the idempotent replay. A banner in every app; a sys-admin Licences page (pilots, air-gapped licence files). Also fixed: All servers asked for `/api/api/admin/nodes`. On lgrai.app 9/9: a stand-in master of the demo org with a 3-day pilot got a licence in `welcome` that the BUILT-IN key verifies (kid `XJ8Nns0gqH9HSjOZ`); the licence API says `{applies: false}` on global; the admin API refused anonymous and an org admin; pilot and node removed; smoke, reads, cookies and PINs pass. Full suite 2810. Open: the daily admin mail (with P2-6), the master-side settings page |
| P2-4a Sign in with LGR, the web | done 2026-10-25 | #227, deployed `v20261025-7af682c1d939`. An authorization-code flow with PKCE (S256), lgrai.app the identity provider. A linked master's sign-in page offers it first (`GET /api/auth/idp/config`) and sends the browser to lgrai.app's `/idp/authorize`, which uses the person's session from the tab, never a cookie. Continue gives a 60-second single-use code bound to the server, its redirect and the challenge (`idp_codes`, node state). The master redeems it with its node token (`POST /api/node/v1/idp/redeem`) for a 5-minute assertion signed with `IDP_SIGNING_KEY` (sealed, lgr-deploy 0a22ec0), verifies it with the key built into the package (`config/src/idp-keys.json`, kid `S6iuZQxKWBBlip1p`, type `lgr-idp+jws`, never the licence's), catches its copy of the person's `tokenVersion` up and enters the membership (`enterOrg`, method `lgr`). Redirects: `lgr://login`, a loopback address, or an org's address under `ORG_ADDRESS_APEX`. On lgrai.app 11/11: a stand-in master of the demo org was authorized by the demo admin's session, a foreign redirect and no session were refused, the code was redeemed with the token and the verifier for an assertion the BUILT-IN key verifies, naming the person and the membership, and was refused a second time; the stand-in was removed. Smokes pass |
| P2-4b Sign in with LGR, the desktop | done 2026-10-25 | #229 (merged; the desktop ships it with its next release). A master's page heads for lgrai.app's `/idp/authorize`, and the system browser has neither the tab's verifier nor the loopback proxy's launch cookie, so the shell takes the flow over (`web.rs#start_master_idp`): the page's `client_id` and `state`, the redirect `lgr://login` and the shell's own S256 challenge (the page's are dropped). The code returns as `lgr://login?code&state`, and `lgr-web` finishes on `/auth/idp/desktop#code&verifier` (`IdpDesktopView.vue`) on the window's own origin, the loopback proxy's. ⚠ A flow is armed only when the authorize page is on the global the master names (`GET /api/auth/idp/config`, asked with the desktop token): armed for any other site, a link of that shape would be a login CSRF. Desktop `cargo test` 188, clippy clean. The full round trip needs a desktop paired with a linked master: P1-11's field lanes |
| P2-4c local credentials set on lgrai.app | done 2026-10-25 | #231, deployed `v20261025-a965d63cb8db`. A person sets a local password, and with an operator code a till PIN, for each of their orgs that has a server, on their lgrai.app account (*Servers in your shops*). Global keeps only an argon2id verifier (`OnpremCredential`, node state), proven by the person's OWN password (rule 3: a `legacy` or admin-set one is refused until they choose their own), and refuses a local password equal to the lgrai.app one. The master's API makes an X25519 seal key (`NodeState`) and publishes its public half in `state/seal-pub.json`; the supervisor signs it into its token assertions with the node key (`seal` claim), and global records it only from there, so a TLS-inspecting proxy holding a node token cannot substitute its own. `GET /api/node/v1/credential-changes` hands the master each live credential sealed to that key (X25519, HKDF-SHA256, AES-256-GCM, every clear field bound in as associated data; nothing of the plaintext in the clear, unlike the backup seal's header hash), a dead one as null, nothing to a server in clone alarm. The master opens them on the identity feed's tick into `local_credentials` (`source: 'lgrai'`, `forOrgId`: never `orgId`, which would bundle it); its PIN sign-in takes them, a live local password replaces the copy of the lgrai.app one in `login()` (never through the tunnel), a `tokenVersion` bump or a deactivation drops them, and a daily full pass removes one lgrai.app no longer has. On lgrai.app 17/17, with a stand-in master of the demo org whose seal key rode in a signed token assertion: the feed waited for the key (409 `no_seal_key`), the account listed the org with the server ready, the demo admin's `legacy` password set nothing (403 `own_password_required`) until chosen again as their own, a local password equal to the lgrai.app one was refused (422 `same_as_global`), a PIN was refused for want of an operator code, the feed answered with nothing readable, the stand-in opened the verifier with its key alone and it verified the local password and not the global one, bound to its item and refused to any other key, and after the removal it travelled as nothing. The tombstone and the node row were removed and the demo account's `passwordSetBy` restored. Smokes pass. Not yet: setting one on the master and sending it up, the move delivering them (P3) |
| P2-5 the identity feed | done 2026-10-25 | #228, deployed `v20261025-7af682c1d939`. `GET /api/node/v1/identity-changes?after=<cursor>` (node token) lists the members of the node's orgs whose `Identity` changed after an `updatedAt|_id` cursor, 200 a page: email, names, `tokenVersion` and active only, never a hash, an OAuth link or a token. A master polls it every 30 s (`IDENTITY_FEED_INTERVAL_MS`, 0 off), keeps the cursor in `NodeState` (no orgId, never bundled) with a daily full pass, updates the people it holds, never lowers a `tokenVersion`, and drops their cached session state, so a password change or a deactivation on lgrai.app ends their sessions there. Polling over the node token keeps it in the API, where the people are. On lgrai.app 10/10: anonymous 401, a stand-in master read the demo org's people with only the six fields and no secret shape, paged by the cursor, nothing new past the last cursor, and its token stopped reading once it was removed |
| P2-6 mail through lgrai.app | done 2026-10-25 | #225, deployed `v20261025-b0f9ab9586c8`. A master's `sendEmail` queues to an `Outbox` (node state, never bundled), and a worker relays each message with the supervisor's node token (`state/node-token.json`, refreshed every 10 minutes, `node_token.rs`) to `POST /api/node/v1/relay/mail`. Global sends it from its own fixed From, only for the node's own orgs and only once that org has turned mail on (`ServerNode.relays[]`: off by default at Control, on at Full; a switch on the Servers page). It is capped at 1 MB of HTML, 8 MB of attachments, 100 an hour and 500 a day per node, and deduplicated for 7 days by a `RelayReceipt` claimed before the send. An emailed invoice answers 202 "queued", and the digest queues one message per recipient. On lgrai.app 11/11, with no mail sent (every request was one global refuses before SendGrid): no node token 401, off by default at Control `relay_disabled`, the org admin turns it on and the Servers list shows it, then two recipients `bad_recipient`, another org `org_not_on_node`, 9 MB of attachments 413 `too_large`, turned off again 403; the stand-in was removed. Smokes pass. Not yet: the VAT, LLM and reference relays (P2-6b) |
| P2-6b documents through lgrai.app | done 2026-10-25 | #233, deployed `v20261025-5ecf1a10bf44`. A master's package carries no OCR sidecar and none of the model credentials, so its document import failed outright (extraction too). The OCR client now relays its three steps when the process is a master with no `OCR_SERVER_URL` of its own (every call site passes its org): text out of a PDF, an AI draft, AI line matching. A job, not a call (a draft outlasts the ingress): `POST /api/node/v1/relay/documents` answers 202 and the master polls; the same request id is the same job (`RelayJob`, node state), so a retry never runs the model twice, and a job lost with global's process is posted again. Global runs it on its own sidecar only when the org's admin turned documents on for that server (a second switch on the Servers page; unset: on at Full, off at Control), never under a clone alarm, within per-server daily caps (500 extracts, 200 drafts, 300 matches) and size limits; only the answer is kept, two days. With it: an EU VAT lookup that cannot run answers 503 `lookup_unavailable`, and a backup's manifest mail on a master attaches no more than the relay carries. ⚠ Relaying extraction is an INTERIM: FR-20.88 wants pdftotext and tesseract (`bul`) in the package and only the LLM steps relayed (P2-6c). On lgrai.app 12/12 with a stand-in master of the demo org: anonymous 401, documents off by default at Control (`relay_disabled`), the org admin turned documents on while mail stayed at its default, a hand-made PDF went in as a job and its text came back from production's own reader (`extract` only: no model, no quota spent), the same request again was the same job, another org and an over-long text were refused before anything ran, and turned off it refused again; the stand-ins and their jobs were removed. ⚠ The reader trusts a text layer only from 40 non-space characters and OCRs (Bulgarian) below: a short Latin line came back as Cyrillic. Smokes pass |
| P2-6c a master reads its own PDFs, offline | done 2026-10-25 for Linux | #240, deployed `v20261025-6668e46137af` (nothing changes on lgrai.app: global reads with its sidecar). Closes P2-6b's interim for Linux (FR-20.88): getting text out of a PDF needs no model. `doc-import/local-extract.ts` is the sidecar's own algorithm (`ocr-server/src/extract.ts`): the text layer from 40 non-space characters, otherwise every page at 300 dpi through `tesseract -l bul --psm 6`, each call time-limited, on this machine's poppler and tesseract (`PATH` or `LGR_PDF_TOOLS_DIR`; present only if tesseract knows Bulgarian; looked up again after ten minutes, so a package installed later counts without a restart). `ocrExtract` on a master reads locally when it can and relays only the draft and the line matching; without the tools it relays extraction as before. So the deterministic parser, which reads most PlusMinus documents from text alone, works with the WAN cut. The .deb depends on `poppler-utils`, `tesseract-ocr`, `tesseract-ocr-bul`. `local-extract.flow` (5) runs both readers on the same bytes and expects the same answer, and runs for real in the release's Linux lane after the .deb pulls the tools in (`LGR_EXPECT_LOCAL_TOOLS=1`: missing tools fail there, never pass silently). Open: Windows, where the package must carry poppler and tesseract with `bul.traineddata`, pinned like `mongod`, with GPL source offers for poppler (an owner decision) |
| P2-7b desktop downloads without a token | done 2026-10-25 | #234, deployed `v20261025-9f8f334a0700`. The repository is public, so the release lookup and the downloads go to GitHub anonymously (a token, when one is set, only lifts the rate limit), a file is fetched from its public address with the storage redirect taken by hand and no credential sent, and downloads count as configured once the repository is known. On lgrai.app with no token sealed: the 0.1.6 page lists its nine files, a signature (228 B) and the whole installer (6.06 MB, a PE) stream through, and a stand-in master of the demo org is offered 0.1.6 over the node feed (200, 14 files, the updater signature for Windows and both Macs) and can fetch what it names (6/6); the stand-in was removed. That closes P2-7's open item |
| P3-1a every model decides what replicates | done 2026-10-25 | #241, deployed `v20261025-6387343140e3` with P3-2b (nothing changes at runtime). FR-20.62's forced decision: each model says next to its schema `replicate(schema, {class: R|S|N|G, orgPath?})` (`db/replication/declare.ts`), and `bun run gen:replication-meta` writes `db/replication/meta.generated.ts` (85 models: 48 replicated, 4 split, 29 node-local, 4 global-only). `unit/replication-meta` fails the build when a model makes no decision, when the committed file is not what the models say, or when a split model leaves a leaf path with no owner or two. Split ownership is declared on dotted paths and the longest wins: `Org` (company data and `settings` the home's; `slug`, `subscription`, `settings.integrations`, `settings.node`, `homeEpochHighWater` global's; matched by `_id`), `User` (the membership the home's; `email`, names, `password`, `oauthProviders` the person's, global's; `lastLoginAt` node-local), `FiscalDevice` (`status`, `lastCommunicationAt` node-local), `Desktop` (presence node-local). A document with no org is never journaled (`ExchangeRate` with `orgId: null` is reference data). CI found the scripts home guard counting the generator as a database writer: it loads the models and connects to nothing, so it is listed as read-only |
| P3-1b a master journals every write of its orgs | done 2026-10-25 | #242, deployed `v20261025-6387343140e3` with P3-2b (off on lgrai.app; on a master it follows the link). FR-20.61: one change stream on the master's database with pre- and post-images, on the collections the metadata calls replicated or split, created explicitly with their images on (FR-20.15; the API's user has `dbAdmin` for it). Every write is journaled whatever made it (a route, a script, a `bulkWrite`, a raw driver write) into `repl_journal`, one row per document keyed `{orgId, coll, docId}` with its latest seq, in ONE transaction per batch (1,000 events or 200 ms, cut only where the commit time changes) with each org's seq advance and the resume token. One tailer per master under a lease on `repl_engine` (5 s renew, 15 s expiry). Seeding journals what an org has with `$setOnInsert`, only after the stream's starting point is saved. ⚠ Lost history (286, 280, 260, 50811, an invalidate or a dropped collection) raises the journal epoch and journals everything again by UPSERT. Deletes route by their pre-image or the row the document has (`{coll, docId}`). Never journaled: a document with no org, an org not homed here, a node-local collection. `ReplJournal`/`ReplOrg` are node state. Found on the way: `o.onBatch?.(await journalBatch(...))` journals nothing when no observer is passed (an optional call skips its arguments). CI found the raw-write scan in `home-write-guard.flow` blind to `.collection<any>(…)`: it now sees through a type argument, and the capture's 12 node-local writes are listed |
| P3-2a pages, the hash chain and the mirror apply | done 2026-10-25 | #243, deployed `v20261025-6387343140e3` with P3-2b, which calls it. Pages (`services/biz/replication/pages.ts`): the journal rows above global's watermark, each document as it is NOW (one snapshot read) or a tombstone, split documents as their home's parts; BSON per document read with `promoteValues: false` (a JavaScript round trip turns an integral Double into an Int32: the hash would break and the mirror hold other types), zstd around, 1,000 documents or 4 MB; built only once the org's seeding at the current journal epoch is whole. The chain hash covers the previous hash, the header and per row `(seq, coll, id, op, sha256(doc))`. ⚠ A master continues only from a page it built itself (`ReplOrg.pages`): global may tell it its hash, but only to pick among those, so a restored, reverted or cloned master cannot continue the chain (FR-20.51). The apply (`apply.ts`, global): refused whole with an alarm (`mirror_state.alarms`) unless the hash matches, the sender is registered for the org (not revoked, no clone alarm, linked at Full: FR-20.54 enforced by global) and its home at the page's epoch, and every row is a replicated collection of that org with stored file paths under it; then ONE transaction of raw driver writes, the watermark and chain last; the last page again is acknowledged without writing; a newer journal epoch waits for a reconcile, another instance (`node_instance`) is refused. ⚠ Split documents are one `$replaceWith` (the home's parts with the mirror's own as they are on the server): a `$set` would keep a field the home removed, a read-then-write could lose a Stripe webhook (AC 33). ⚠ A duplicate key ABORTS a MongoDB transaction: the apply tries again with the stale same-org document out of the way (deleted, or PARKED under `~stale~<id>` when split, since its person and sanctioned link travel in no page) and asks for it again (`resend`); another org's key or `_id` refuses the page. An `identityId` the mirror never had is applied without the link, inert, with an alarm (FR-20.63); a new membership gets inert person fields. `MirrorState` (global) and `NodeInstance` (master) are node state. 13 flow tests on two databases of one replica set incl. the real capture end to end, 5 unit tests; the full suite 2883/0 locally. Found: a page is read at the majority point, which can trail a `local` read by the batch that just committed (an end-to-end flake, fixed in the test). ⚠ GitGuardian incident 38995768 on its fixtures is a false positive (a literal username beside `'global-hash'`), rewritten in #245; the dashboard incident wants marking |
| P3-2b the mirror's bulk transport | done 2026-10-25 | #245, deployed `v20261025-6387343140e3` together with P3-1a/1b/2a (#241–#243; the first change of the mirror that runs on lgrai.app). The master's API: control-socket `GET /replication`, `POST /replication/page {orgId, after, afterHash}` (the page's bytes with `x-lgr-page-to`/`-hash`, 204 when nothing is new, 409 with the reason), `POST /replication/resend` (EJSON, the ids keep their types); the capture follows the link (the supervisor's registration file says Full: on; Control or unregistered: off and the stream stopped, the journal kept; `LGR_REPLICATION=on|off` overrides). Global: the bulk `welcome` carries each org's `mirror {watermark, chainHash, journalEpoch, instanceEpoch}` (FR-20.67); a binary zstd frame on an authenticated bulk socket is a page → `applyPage` → `page-ack` / `page-refused` / `page-error`; never before hello, on the interactive socket, under a clone alarm or from an outdated master, and the node is the token's, never the page's. The supervisor: `control::call_with` (a body, a binary answer, a cap) and `replication.rs`, a pump on the bulk session for the orgs it is home of at Full: one page in flight per org, built by the API from the last acknowledged point; `behind`/`gap` start again from global's watermark; another history, epoch or an unknown chain STOPS that org (P3-7's re-seed or reconcile is a person's call); anything else waits ten minutes; no answer in a minute builds it again; `lgr-server status` shows `bulk.replication`. ⚠ A page is read at the majority point, so "nothing to send" right after a commit is not "caught up". Tests: `replication-transport.flow` (8: the link switch, the control socket over a real AF_UNIX socket, global's bulk socket with a real registration and token), Rust 146 + clippy clean (the pump, the uplink's bulk session against a fake global, a 70 KB binary answer byte for byte); the full suite 2902/0 locally. On lgrai.app 13/13 (scratchpad p3-2b/verify-mirror-cloud.ts): a stand-in master registered at Full got the bulk welcome with the mirror position (0, no hash); a well-formed page for the demo org (homed on global) was refused not_home and nothing was written (contacts 51 → 51, the page's own contact absent); a non-page frame was malformed; a page on the interactive socket was bad_channel; a stand-in linked at Control was refused not_full; both stand-ins were revoked and their rows and the one mirror_state row their refusals left were removed. Smoke 11/11, reads, cookies 17/17, PINs 10/10. And the whole path with REAL processes (#246, merged 2026-10-25: `two-node/mirror-e2e.script.ts`, and `LGR_SERVER_EXTRA_CA`, a PEM file of extra roots the supervisor trusts, set only in its own service environment): a real lgr-server registered at Full with a local global behind T-1's TLS front and chaos proxy, 11/11 twice: the org mirrored document for document, a cut link with offline inserts/renames/deletes caught up, a 400-document burst through 48 KB/s arrived whole, no alarm. Also: #243's GitGuardian incident 38995768 (a fixture's literal username beside `'global-hash'`) is a false positive; the pattern is gone here |
| P3-6a the move to a master | done 2026-10-25 | #253, deployed 2026-10-26 in `v20261026-a3972b1f6173`. Field test on lgrai.app (scratchpad p3-6a: `ft-setup.ts` in the pod makes a throwaway org, `verify-move-cloud.ts` plays its master, `ft-cleanup.ts` removes it all): 17/18 and one false positive. The check "the copy carries no password" also matched the clear `"kind":"password"` label of the `$credentials` section, which is part of the sealed item's AAD. Proven offline: the documents, the people and the org were clean. Everything was removed afterwards. FR-20.79: an org admin moves the org to one of its servers at Full ("Move here" on the Servers page; `/api/org/:orgId/moves` preflight / start / current / abort, `admin.settings`, global only). Global runs it (`services/biz/move/move.service.ts`, `org_moves`, node state): preflight, every check at once (home here, no other move, registered at Full, no clone alarm, its SEAL KEY known, both sockets live, healthy in 3 min with 1 GB free, no till open, no fiscal command, no job, every member's local credential or the admin's acknowledgement); the freeze (`OrgHome.state: freezing`: the home gate and the write guard refuse the org's writes), the copy only after 2 × `HOME_CACHE_MS`, then the desktop enrollment codes and keys revoked; the copy (`move-bundle.ts`: every R/S collection as canonical EJSON read with `promoteValues: false`, zstd, + the org-rooted files sidecar); the master's digests over the same projection; the flip in ONE transaction that first claims the move (epoch + 1, home the master, `homeEpochHighWater`, the org's `mirror_state` deleted: the master's first pages re-send the copy on a new chain), then `rewelcomeNode` closes the node's bulk socket (4410 `home_changed`, any other pod in its 30 s tick) because the pump pages only the orgs its welcome named. The master (`move-worker.service.ts`, every 10 s, node token): frozen at the new epoch, downloads + sha256, imports into an EMPTY org (raw writes; refuses data already there or a person whose email another holds), opens the credentials with its seal key, restores the files, resets both feeds, reports; `done` → active + the arrival in the org's own audit trail; `aborted` → removes only what it imported. Found on the way, each a field failure: ⚠ the copy must carry the PEOPLE (`$people`: who they are, never a password, OAuth link or other org) and their local credentials SEALED to the master's key (`$credentials`), because a master signs people in against its own `Identity` rows and BOTH feeds skip people it does not hold, moving their cursors past them (credentials would have waited for the next daily pass: AC 54); ⚠ the audit trail is org data, refused on global once the org is frozen (the start's entry is awaited before the freeze, the master records the arrival); ⚠ global's own org-scoped records (`DesktopEnrollmentCode/Key`, tenantPlugin) are refused by the write guard during the freeze (raw writes, listed); ⚠ the master's API trusted only the roots the supervisor exports, which lacked `LGR_SERVER_EXTRA_CA`, so behind such a middlebox the API's own calls (feeds, outbox, the move) failed while the supervisor's got through (the export carries it now); a flip cut short by a crash is finished by the master's next report. ⚠ For P3-6c: `collectionDigests` is over STORED field order and the mirror apply reorders split documents, so a move back needs an order-insensitive digest. Tests: `move.flow` (12), `two-node/move-e2e.script.ts` with real processes 18/18 (a real lgr-server from preflight to the flip to the mirror equal again), the full suite 2913/0 locally, Rust 152 + clippy. Not yet: the desktops' re-point (P3-6b), master → cloud (P3-6c), promotion (P3-6d), fenced export/import (P3-6e) |
| P3-6b desktops follow their org | done 2026-10-26 | #287, deployed `v20261026-001c2640626f`. FR-20.82: after a move to a master, global tells each of the org's desktops where the master answers on the shop's LAN and which CA to pin there; the desktop keeps its id and its key (its registry row moved with the org), so nothing is re-enrolled. Global: the supervisor's health frame carries `lan {url, caFingerprint}` (`state/lan.json`, while the LAN ingress is on), kept only in a desktop's shape; `desktop:repoint` on `/ws/desktop` is an EdDSA JWS (typ `lgr-repoint+jws`, 30 days) for ONE desktop, its org, the master and the move's epoch, signed with the new `REPOINT_SIGNING_KEY` (sealed, lgr-deploy 97cd664; public half `config/src/repoint-keys.json`, its own keys as the licence and identity keys are); sent at the flip, at every later authentication and on the heartbeat, then `org_moved` and a close (an older shell takes it as any refusal), nothing written on global; `desktop:moved` when global cannot say where. ⚠ The signature is the point: a till reaches lgrai.app through the OS store, so a TLS-inspecting middlebox it trusts could otherwise send it to a server of its own. Also: the fiscal bridge refuses a moved org's desktop (`org_moved`) before marking a device online, and `spaErrorHandler` maps `HomeElsewhereError` to the home gate's 409 (a desktop's `PUT /self` was a 500). The shell (`repoint.rs`, `follow_repoint`): believes it only under a built-in key, for its own id and org, above `settings.homeEpoch` (no replay), for a LAN origin `trust::may_pin` allows, within a day of its corrected clock; then `trust::confirm`s the CA, saves server + pin + epoch and RESTARTS (the bridges cannot follow in place; a move needs every till closed); not followed, an `org-moved` banner on the Overview (×4) offers to pair, and the next connection brings it again. The shell and global verify ONE vector (`repoint-vector.json`, stored as its three parts: a committed JWS trips GitGuardian, incident 39074416, a false positive). Field test on lgrai.app 26/26 (scratchpad p3-6b/verify-repoint-cloud.ts with p3-6a's ft-setup/ft-cleanup): a stand-in desktop of a throwaway org got, at the flip, a re-point that verifies under the key BUILT INTO the release (so the sealed key is the right one), naming it, its org, the master, the LAN address and pin; a later connection was told the same and never served; a desktop write was a 409; the P3-6a move passed again; everything removed. Tests: `desktop-repoint.flow` (9), Rust `repoint`/`presence`/`uplink` tests, the full suite 3433/0. ⚠ Not walked with a REAL shell yet (the build machine holds a real enrolled desktop): owed to the VM lane before the next `desktop-v*` release |
| P3-3 the mirror's files | done 2026-10-27 | #288, deployed `v20261027-2fe0402227f4`. FR-20.66, FR-20.69: an org homed on a master sends its files to lgrai.app's mirror behind its documents, on the bulk socket; global stores and reads them BY CONTENT, per org (`<UPLOAD_DIR>/<orgId>/blobs/<sha256>`, `mirror_blobs`, node state), never where a mirrored row says. The lane: once an org's pages are caught up the supervisor asks `blob-sync`; global answers `blob-want` with what ITS rows of that org name and it does not hold (current documents, `File` rows, archive units; 64 at a time). ⚠ Computed per org and from nothing the master lists, which replaces the plan's `blob-have {sha256[]}`: an answer from the master's own list, or a store shared across orgs, would tell any master whether another org holds some file (AC 52). The master's API reads 1 MB chunks by content in its own org (`POST /replication/blob`, `LGRB` frames, not zstd's magic) and hashes the file before the first byte leaves; global appends each at its own offset (a transfer resumes), names the file only once whole and hashing to it, retries a bad one with a growing wait, and counts one the master cannot read (`blob-unavailable`) as missing there. Pages first; while files wait every other turn is theirs. On lgrai.app a mirrored org's documents, versions and archived documents open by content (an archived one read out of its unit's blob, never written back: AC 63); global's own copies from before a move are taken by their hash (copied, never hard-linked), never sent again. Records only (the metadata-only option): `Org.settings.node.mirrorFiles`, global's part of the org, on the Servers page ("Files on lgrai.app", ×4) via `GET/PUT /nodes/mirror`, which re-welcomes the master; `MIRROR_FILES_MAX_GB` caps an org. `mirrorFilesStatus().complete` is what P3-6c's move back waits for. Found by the real-process mirror e2e, both fixed: ⚠ the pump paused an org TEN MINUTES on the API's `not_full`, which right after a registration at Full is only its 5 s link cache lagging (a P3-2b race, earlier runs were lucky): `not_ready`/`not_full`/`not_home` now wait 10 s; ⚠ the switch's `Org.updateOne` let Mongoose set `updatedAt`, the HOME's field, on a mirrored org (now `timestamps: false`). Field test on lgrai.app 28/28 (scratchpad p3-3: `ft-setup.ts` makes a throwaway org with a document global holds and one only the stand-in has, `verify-files-cloud.ts` moves it to a stand-in master and plays its file lane, `ft-cleanup.ts`): global adopted its own copy and asked only for the master-only 1.5 MB file, which arrived in two chunks (a repeated chunk told where to resume); a stray content and another org's chunk and ask refused; both documents open by content; records only re-welcomed the stand-in and stopped the files while held ones keep opening; everything removed (0 org/home/move/blob/node rows, upload dir gone). Tests: `mirror-files.flow` (9), Rust `replication` 14 (7 new), `two-node/mirror-e2e.script.ts` with a real `lgr-server` 18/18, the full suite 3437/0. Not yet: removing blobs no row names, pacing (P3-2c), blobs back at their paths when an org comes home (P3-6c/d) |
| P3-6c the move back | done 2026-10-27 | #289 + #290, deployed `v20261027-fb90b3cae3f2`. FR-20.80: the org admin moves the org from its server back to lgrai.app ("Move back to lgrai.app" on the home server; `POST /moves/preflight` and `/moves/` with `{to: 'global'}`). NO copy travels: global's mirror holds the org, and the move waits until it holds ALL of it (`services/biz/move/move-back.service.ts`; the master's half `move-worker.service.ts#moveBack`; `org_moves` `kind: 'to_global'`). Preflight, every check at once: the home server registered, Full, connected and healthy, no till open and nothing printing there (its health frame's `posOpen`/`fiscalInFlight`; unknown is not 0), a live mirror, every file here or on its way (one the server cannot send blocks unless left behind). Asked (`freezing`): the master refuses while a till, a print or a job is busy; otherwise it writes the move into the org's audit trail and freezes the org at home (`OrgHome.state: 'freezing'`; the capture never disables an org, so its last pages and files still go). Drained (`copying`): from twice the home cache plus a capture round, the master reports its journal head; global answers what it waits for: pages up to the head, every file (a records-only org sends them now), then `need: 'digests'`. ⚠ `homeDigests` (`move/home-digest.ts`) are ORDER-INSENSITIVE over the home's parts, since the mirror reorders split documents; a mismatch WAITS, only the timeouts abort (30 min to freeze, 6 h to drain). Verified: global's tick puts every file back where its row says (`placeFilesBack`, idempotent; global reads an org homed here by path), then the flip in one transaction that claims the move (epoch + 1, home global, `homeEpochHighWater`, `mirror_state` gone); the content store after. The master leaves on `done` (home global at the new epoch, a read-only copy kept); its desktops get `desktop:moved` (`movedFor` on a master). An abort unfreezes it there; global writes no audit entry for it. Field test on lgrai.app 37/37 (scratchpad p3-6c/verify-moveback-cloud.ts with p3-3's ft-setup/ft-cleanup): the forward move, the files, a real page from the stand-in (the mirror live), then the move back: global asked for the digests, waited on a wrong one, took the stand-in's digests of its own copy as equal, put the master-only file back (1 placed, 1 present) and flipped to epoch 2; global writes the org again, both documents open from their paths; everything removed. Tests: `move-back.flow` (7), the real-process `two-node/move-e2e.script.ts` there and back (29 checks), the full suite 3444/0. The second step (#290): the desktops follow on their own. The `done` answer carries one CLOUD re-point per active desktop of the org (`cloudRepointsFor`: the P3-6b JWS with `node: 'global'`, global's own public https origin from `OAUTH_BASE_URL`, NO pin), signed afresh each answer; the master keeps them (`NodeState cloud-repoint:<org>`, asking again if the answer was lost) and its `movedFor` hands each desktop its own. The shell (`repoint.rs`) believes a pinless instruction ONLY for the cloud built into it (`CLOUD`, `https://lgrai.app` unless `LGR_CLOUD_URL` at build time): another is `not_our_cloud`, a cloud one with a pin `bad_claims`; followed, it drops the master's pin, saves the cloud and the epoch, restarts. The shared vector was regenerated (new throwaway key, four instructions, kept in parts). Field test 40/40 on `v20261027-fb90b3cae3f2` (scratchpad p3-6c/verify-cloudrepoint.ts): the stand-in desktop's instruction verifies under the key BUILT INTO this release, back to `https://lgrai.app` at epoch 2, no pin; cleaned up. ⚠ The shell's half reaches the tills with the next `desktop-v*` release, after the real-shell walk the VM lane owes; until then they show the org-moved banner. A later move to the same master needs its read-only copy removed first |
| P3-5 read-only mode | done 2026-10-27 | #291, deployed `v20261027-2d88b76a3f24`. FR-20.75: above every page of every app, `ui-shell/HomeBanner.vue` says when the org is not written where it is open, from `GET /api/org/:orgId/home` (`services/biz/home/home-status.service.ts`; any member, in the PIN scope, nothing secret): on lgrai.app for an org homed on one of its servers, which server, whether it holds both sockets (and since when not: `lastSeenAt`) and as of when the copy holds (`mirror_state.lastPageAt`): info while online, warning offline; on a master for an org that went back, the read-only copy it keeps; anywhere, `moving` while a move freezes the org. Polled every two minutes. A refused write says why in the reader's language: the shell registers its words for a 409 the server names by code (`setRefusalTranslator` in `ui-shared/useHttpClient`), and the interceptor rewrites `data.message`, which every view already shows (`org_home_elsewhere` → `home.writeRefused`, ×4). Field test on lgrai.app 31/31 (scratchpad p3-5/verify-home-cloud.ts with p3-3's ft-setup/ft-cleanup): the org says it is written on the stand-in, connected; a write meets the 409 by its code; with the stand-in's sockets closed, offline and since when; cleaned up. Tests: `home-status.flow` (4). The org's own address and its static notice came with the tunnel (#309, P3-4b): while the server is not connected the address answers a 503 notice and never a sign-in, and no lgrai.app token, cookie or header is set on an address (field-tested in the tunnel's 16/16) |
| P3-6d promotion | done 2026-10-27 | #292 + #293, deployed `v20261027-44f741c4b8d4` then `v20261027-52382ca0db0d`. FR-20.81: when an org's server is lost for good, the org admin makes lgrai.app's mirror its home ("Promote lgrai.app's copy" on the home server's row while it is not connected; `POST /moves/promote/preflight` + `/moves/promote`; `services/biz/move/promote.service.ts`; `org_moves` `kind: 'promote'`). The danger is a server that is only cut off, still issuing invoice numbers, so a promotion takes EVIDENCE and FREEZES the legal series. The evidence: connected on neither socket; 24 h of silence unless destroyed is attested (`not_silent_long_enough`); the tills disconnected; the slug typed; the dialog states the loss window AND the duplicate-number risk, and the files lgrai.app lacks. The move is created `verifying`; the move-back tick places the files and flips in one transaction (epoch + 1, home global, `homeEpochHighWater`, `mirror_state` gone, `OrgHome.seriesFrozen`), then records the promotion and its evidence in the org's audit trail, which lives on lgrai.app from then on. Legal series = `SALES_DOC`, `CASH_SALE`, every `UNP-<device>`: `getNextNumber`/`generateUNP` refuse 409 `series_frozen` until `recordLastNumbers` (the Servers page's card; every series required, `ensureSequenceAtLeast`, never lowered, audited). ⚠ Every issuing path refuses BEFORE it moves anything (`issuableRefusal`): `/send` before its claim and its dispatch, the register's insert (a storno gives its claim back), an invoice for a cash sale, an import's conversion. Refused only at the allocation, `/send` would have left a draft that had already dispatched. The old server, back however late, fences itself (`move-worker.service.ts#fenceHere`: home global at the new epoch, `state: 'fenced'`, `fenceCutoff`). ⚠ A done promotion stays in `movesForNode` past the 30-day window; global's welcome names the org home global, so the pump sends nothing; a REVOKED server is never told (revoke a stolen one, not one that may come back). Banner: 'numbering waits' on lgrai.app, 'writes nothing more' on the fenced server. #293: the field test found the banner saying 'numbering waits' under 'numbering resumes' for up to its 2-minute poll, so the Servers page now announces a home change (`ui-shared/useHomeChanged`) and the banner looks again at once. Field test on lgrai.app 42/42 twice on the first release, 44/44 on the second (scratchpad p3-6d/verify-promote-cloud.ts + ui-step.mjs, a headless Chromium driving the real dialog and card with the throwaway admin's session; p3-3 ft-setup/ft-cleanup). It ran: the forward move to a stand-in, its file and one page; the stand-in vanishes; off, a wrong slug and tills refused; the dialog promotes on 'destroyed'; the flip with the file placed; a draft's `/send` and a cash sale refused `series_frozen` before moving anything, while a proforma issues; the card records SALES_DOC 41 and the draft issues INV-2026-00042; the stand-in, back, finds the promotion with cutoff 1 and is welcomed with home global; the banner follows at once. Everything was removed after each run. Tests: `promote.flow` (4); the real-process `move-e2e.script.ts --promote` 32/32 (a real lgr-server stopped, the org promoted, the server restarted and fenced at exactly the cutoff); the move back 28/28; the suite 3452 + 1 mid-run artifact (24/24 re-run); CI green. Replacing a dead server = promotion + a move to the new machine (a till session the lost server left open blocks the move's `no_till_open` until closed without the fiscal device). Not yet: the export/import of what a fenced server wrote above its cutoff (P3-6e, FR-20.84) |
| P3-6e fenced export (first half) | done 2026-10-27 | #294, deployed `v20261027-f10d75b0ada0`. FR-20.84: a server that comes back after a promotion fences itself (P3-6d), then EXPORTS everything its journal captured above the cutoff and sends it to lgrai.app for a person to review (`services/biz/move/fenced-export.service.ts`; the master's half `move-worker.service.ts#exportFenced`). Nothing of it is written into the org: bringing the sales into the books is the audited import, the second half. The export (`lgr-fenced/1`, one zstd stream) holds every document behind a `repl_journal` row above `fenceCutoff`, as a move carries it. ⚠ It also holds every row of another journal epoch than the cutoff's: a lost history journaled them again, so whether global saw them is unknown (the promotion now records the mirror's epoch, `OrgMove.fenceJournalEpoch`, and `movesForNode` hands it over). It carries deletions, and inline the bytes of the files those rows name (`DocFile.currentPath`, a local `File.storagePath`; a missing one is counted); a header and a trailer with every section's sha256. It is built once and kept on both sides under the org's `docs/fenced/`, so both sides' backups carry it, and is never discarded (the Прил. 42 evidence). It is sent in 4 MB chunks at the offset global holds (`GET`/`PUT /api/node/v1/moves/:id/fenced-export`, 16 a tick): a wrong offset is answered 409 `offset` with where global stands; the first chunk fixes size and sha256 for good (`export_changed`); writes are positional and never truncate. When whole, global checks the sha256 and every section against the trailer. ⚠ It takes one org's data only (AC 38: another org's document, an uncarried collection or a path outside the org's tree refuses it); a refused bundle is kept (`fenced_exports`, node state). The review: `GET /moves/fenced-exports` and a card per export on the Servers page, each sale checked against lgrai.app NOW: new, already here (changed after the cutoff), or its number given to another document. Field test on lgrai.app 22/22 (scratchpad p3-6e/verify-fenced-cloud.ts + ui-step.mjs fenced): forward move, page, the stand-in vanishes, promotion (destroyed), last number 41, global issues INV-2026-00042; the stand-in, back, finds the promotion with cutoff 1 and journal epoch 1, exports with the real `writeFencedExport` (a customer, a sale it numbered 42, a document with its file), sends it in two chunks (one twice: told the offset; another sha: refused), global keeps it; the review names the collision in the API and on the page; nothing written into the org; cleaned up. The first run's one UI FAIL was the test's own regex (a heredoc ate `\s`); re-run 3/3. Tests: `fenced-export.flow` (6), `promote.flow` (4), real-process `move-e2e.script.ts --promote` 37/37 (the shop's link CUT by the chaos proxy, a sale made while cut, the promotion, on the link's return the fence and the export with exactly that sale and its customer, the same bytes on both sides, the review naming the collision), the move back 28/28, the suite 3458 + the 1 fixed (35/35 re-run), CI green. ⚠ Found for the import: `invoice.posted` is NOT idempotent (clear the site's `journalEntryId`, post only while empty); cash sales journal per till session at close, guarded by `session.journalEntryId`; `createInvoiceStockMovement` takes `allowNegative`; `{orgId, invoiceNumber}` is UNIQUE, so a collision needs a schema decision. Not yet: the audited import (insert unchanged with provenance, book on lgrai.app; collision → credit note + re-issue) |
| P3-6e audited import (second half) | done 2026-10-27 | #295, deployed `v20261027-15dbde4c18de`. FR-20.84/FR-20.51/AC 37: "Bring into the books" on a fenced export's review card (`POST /moves/fenced-exports/:id/import`, admin, asked once); global's `fenced-import-tick` runs it in batches of 200 under a 2-minute lease, phase by phase (what a sale names; till sessions; sales; movements; documents with their files; the site's audit trail), one `fenced_import_items` row per document (node state) (`services/biz/move/fenced-import.service.ts`). ⚠ Each batch first asserts the org is written HERE: the writes are raw (type-exact, original ids) and the org may have moved since the request. KEPT AS IT WAS (Прил. 42): own `_id`, number, dates, content; a sale also gets `Invoice.importedFrom` {kind, exportId, moveId, nodeId, at, by}; what points at what stays behind is dropped (the site's `journalEntryId`s, `register.movementId`). BOOKED HERE as lgrai.app would have: an issued sale's stock (`createInvoiceStockMovement` with `allowNegative`: the goods left), its entry, each payment's entry, its orders; an invoice for a cash sale books nothing (#171); a bill its receipt; a till sale its stock, its session (the site's entry dropped) posted at the end only if EVERY sale of it came in; a movement the site applied (`completed`/`confirmed`) inserted as a draft then `confirmMovement`, under the next number if lgrai.app used its own; the site's journal entries never copied. All or nothing per document (a sale whose stock cannot be booked is taken out again). LEFT FOR A PERSON, each with why: `same_id`, `number_taken`, `missing_reference`, `made_by_its_sale`, `unique_conflict`, `deletion` (never applied), `not_imported_kind`; a draft's taken number gets the next draft number. Numbering continues above every imported number, each device's УНП included. Resumable: a document already ours is booked on, never inserted twice; every booking checks what it would create. Along the way: `handlers.ts` exports `postInvoiceJournal`/`postPosSessionJournal` (refactor only) and a new `postPaymentJournal` (ONE payment, read raw: ⚠ the repository's invoice drops its payments' `_id`s, so it stamps with a positional `$set`); ⚠ `confirmMovement` leaves `completed`, not `confirmed` (the first draft tested only `confirmed`, which would have inserted applied movements without moving stock); the review shows each sale's outcome and the server's own name, with plural-free counts. Field test on lgrai.app 33/33 (scratchpad p3-6e/verify-import-cloud.ts + ui-step.mjs import): the export as in the first half plus INV-…-00043 the site sold, the import through the real button and dialog; 00043 in the books exactly as written with its provenance, its customer, its document's file opening; 00042 left as `number_taken`; lgrai.app's next invoice 00044; asked once; cleaned up. Tests: `fenced-import.flow` (3: a real export of a second database playing the site imported to the end and checked against the books, a crash repeating nothing, the refusals incl. an org that moved away), real-process `move-e2e.script.ts --promote` 43/43, the suite 3461 + the raw-write list (fixed; 78/78 re-run), CI green. ⚠ NOT YET: a legal number issued twice. Both documents must exist under one number (both customers hold one; the VAT ledger lists both) and `{orgId, invoiceNumber}` is UNIQUE, so the remedy (credit note + re-issue of the later) needs that index relaxed (e.g. `{orgId, invoiceNumber, numberClash}`, unchanged for every normal document): a schema decision asked of the owner. Polish owed: the review card's intro still says nothing is written into the org after an import |
| P3-7a restore lock | done 2026-10-27 | #296, deployed `v20261027-00b89ab82411`. FR-20.51: on a master, for an org written there, the legal series LOCK (`OrgHome.seriesFrozen`, the promotion's lock, now with `reason` `promoted` / `restored` / `went_back` / `clone` and a `detail`) until a person records the last numbers (`services/biz/home/series-lock.service.ts`). What locks them: an in-app restore right before its first write (a refused one locks nothing); the journal below its own high-water mark, kept OUTSIDE the database in `journal-hwm.json` beside the node token, checked before the API serves and every minute; global's word, read every minute from `GET /api/node/v1/self` (now `cloneAlarm` and `wentBack`: pages refused as `instance_changed` / `stale_journal` / `diverged` more recently than the last applied page). The unlock moved to `numbering.controller.ts` on EVERY node (`GET`/`POST /api/org/:orgId/numbering/last-numbers`; the move routes 404 on a master), resumes above the person's reading and, on a master that can ask, the mirror's (`GET /api/node/v1/legal-series?orgId=`: ⚠ a query parameter, since a path with `:orgId` is a user's org route to the tenant guard and its reachability test), records `seriesUnlockedAt` and resets the mark; an org arriving by a move resets it too. The Servers card says why numbering waits (×4) and pre-fills the higher of site and mirror. Field test on lgrai.app 51/51 (scratchpad p3-7/verify-lock-cloud.ts + ui-step.mjs, P3-6d's promotion run whole on the moved routes): `/self` with no alarm, the stand-in reading its org's legal series off the mirror (another org's, a malformed id and no token refused 404/404/401), the old `/moves/last-numbers` gone, the card's reason after the promotion ("lgrai.app's copy became the organization's home when its server was lost"), numbering resumed at 41 → INV-2026-00042; cleaned up (0 orgs/homes/moves/blobs/docs/nodes/uploads). Tests: `series-lock.flow` (4), real-process `move-e2e.script.ts` 29/29 (no false lock while pages flow) and `--promote` 43/43, the suite 3465 + the tenant reachability catch (fixed), CI green. Found right after, fixed in P3-7b/c: a Replace restore on a master still replicated its old state to the mirror; a reverted disk took its own mark back with it; and a refused history re-sent on every pump session re-locked after the unlock |
| P3-7b a restore never overwrites the mirror | done 2026-10-27 | #297, deployed `v20261027-807f9d6322e0`. AC 36's "a restored master cannot overwrite the mirror": an in-app **Replace** restore on a master deleted and rewrote the org's documents with raw writes the capture journals like any other, so the chain continued and its pages took the mirror back with it, deleting there what the backup lacked. Now (`replaceRefusedHere`, before anything is read or written, no `RestoreRun` row) a Replace is refused on a master lgrai.app knows: registered at any link level, capturing, or with pages of the org built; the way back to a backup is a move to lgrai.app and a restore there. Only a Replace locks the legal series (where it may still run, on a server lgrai.app never knew): a Merge only inserts what is missing and clamps every counter upwards. The journal below **lgrai.app's watermark** locks them too (`went_back`): global's mark outside the database, which a healthy master is never behind; ⚠ it catches a reverted VM disk, whose own `journal-hwm.json` went back with it. `GET /api/node/v1/self` carries `mirrors` (per org with a chain: `watermark`, `lastPageAt`); the lock tick's first run is at start. Field test on lgrai.app 14/14 (scratchpad p3-7/verify-reseed-cloud.ts with `FT_ONLY_B=1`, P3-7a's checks and the forward move again): `/self` names the stand-in's org at watermark 1 with its last page's time; cleaned up. Tests: `series-lock.flow` (6), real-process `move-e2e.script.ts` 29/29 (no false lock while pages flow), the suite 3468/0, CI green |
| P3-7c a master records that its history went back | done 2026-10-27 | #298, deployed `v20261027-0e14c29cf781` together with P3-7d (field test below). A restored database the master could no longer continue went unnoticed (the pump stops on `chain_unknown` without a word to global), and a refused history re-sent on every pump session re-locked after the unlock (global dates each refusal anew). Now `buildPage` says `wentBack` when lgrai.app holds pages past the newest this database ever built (below that an unknown chain concludes nothing: global may be the one restored); `noteWentBack` RECORDS it once on the org's journal row (`repl_orgs.wentBack {at, reason, detail}`) and numbering locks with the record, never with the sign (the mirror's refusals and the journal below global's watermark too); the re-seed is what clears it. ⚠ A latent P3-2b bug: `repl_orgs.pages` kept the 32 newest, so 32 rebuilds while global could not apply evicted the page global stands on and the org stopped for good; that page is now never evicted, and a page built again is recorded once. The master tells lgrai.app every minute (`reportOrgState` → `POST /api/node/v1/org-state` → `ServerNode.orgState`: head, the record, the lock with its reason; global keeps only the server's registered orgs, known reasons, bounded text, no future date), shown on the Servers card as "Database went back" / "Numbering locked" chips (×4). Tests: `series-lock.flow` (7), `replication-pages.flow` +2 (the anchor through 40 rebuilds; went back vs nothing concluded), the suite 3470 pass / 1 fail = the raw-write inventory (fixed, re-run 33/33; 0 fail in P3-7d's run, which carries it), real-process `--reseed` 39/39 (the real master found its own database gone back through this check), CI green |
| P3-7d re-seed from the mirror | done 2026-10-27 | #299, deployed `v20261027-0e14c29cf781` with P3-7c. FR-20.71, AC 36: a master whose database went back is re-seeded FROM lgrai.app's copy, which is REPLACED onto it, never merged ("only what it lacks or holds older" would bring back what was deleted since). `org_moves {kind: 'reseed'}`, home and epoch unchanged (`services/biz/move/reseed.service.ts`; the server: `move-worker.service.ts#reseedHere`). Preflight (`POST /api/org/:orgId/moves/reseed/preflight`, admin, 13 checks): the server is the home, at Full, no clone alarm, its seal key, connected and healthy, room, no till open, no print; the mirror has a chain; and the server's database WENT BACK (its org-state report, or a refusal since its last page). Start (`POST /moves/reseed {slug}`): global builds the move bundle of the MIRROR plus `buildMirrorFilesSidecar` (every file the rows name, from the content store by hash, at its row's path). The server re-seeds only with `repl_orgs.wentBack` set; freezes the org and clears its page chain; KEEPS everything it holds once, for good, under `<org>/docs/reseed/<move>.ndjson.zst` (its backups carry it), with what the copy lacks (documents only there, issued sales with their numbers); replaces the org and its files; reports `copied` with `replaced`. The flip compares the server's digests with the COPY's (global's split fields may change meanwhile), deletes `mirror_state` and re-welcomes: a new chain from 0, nothing on the mirror deleted. Done: unfrozen, the record cleared, the mark reset, the org's trail; ⚠ legal numbering STAYS locked until the site's last numbers are recorded. Aborted: rolled back from the kept copy, then unfrozen. ⚠ Both routes are for an org written ELSEWHERE: without `READ_ONLY_WRITES`/`GLOBAL_STATE_WRITES` entries the home gate answered 409 `org_home_elsewhere`, which only the real-process e2e saw. UI: "Re-seed from lgrai.app's copy" on the home server's row, the dialog (checks, what is replaced and kept, the slug), the banner with what was kept (×4). Field test on lgrai.app 37/37 for c+d together (scratchpad p3-7/verify-reseed-cloud.ts + ui-step-reseed.mjs, P3-6a's move first): the stand-in says its database went back, the Servers row shows "Database went back" + "Numbering locked" with the reason, the re-seed's dialog (13 checks green, the warning, the slug) started through the real UI, the copy of the mirror arrived whole with both files at their rows' paths, the stand-in reported what it kept and global flipped, the banner said it kept 29 documents, 1 not in lgrai.app's copy; a second re-seed waits for the new chain; cleaned up (0 orgs/homes/moves/blobs/docs/nodes/uploads). Tests: `reseed.flow` (7), real-process `move-e2e.script.ts --reseed` 39/39, default 29/29, `--promote` 43/43, the suite 3478/0, CI green. Bringing the kept sales into the books: P3-7g |
| P3-7e a clone on the shop's network | done 2026-10-27 | #300, deployed `v20261027-8c533fb50751` with P3-7f (lgrai.app's side is one string ×4; the rest is the server's, in the next server release). FR-20.51, AC 50: two machines with one node identity (a copied disk, a cloned VM) are two homes; global catches the pair once both are linked (two live uplinks), and now the shop's network catches it, linked or not. The LAN advert carries this start's nonce (`boot`, the uplink's `bootNonce`, generated once per start and shared by both); every 5 minutes the supervisor browses `_lgr-server._tcp` (the OS's DNS-SD on Windows, the desktop's code ported; `mdns-sd` elsewhere) for this node from ANOTHER start at ANOTHER address (`packages/server/src/lan_clone.rs`), and PROBES each: a TLS handshake with its LAN ingress that trusts only this server's own LAN CA and checks no name (`OurCaOnly`, rustls-webpki). ⚠ The probe is what makes it evidence: an advert is anyone's to send, and a crash leaves this machine's own TXT record in caches for up to 75 minutes after a DHCP change; only a copy of this disk completes the handshake (a clone re-issues its certificate for its own address under the same CA). A confirmed clone goes to `state/clone.json` (`at` renewed at every sighting); the API reads it at start and every minute (`lanCloneTick`) and locks legal numbering (`clone`) where `at` is past the unlock, so a clone still answering after a person recorded the numbers locks again. Only while the LAN ingress is on. Tests: Rust `lan_clone` 4 (what is a candidate; what is recorded; a REAL handshake: a copy of this disk completes it with a re-issued certificate, another CA and nothing listening do not), `series-lock.flow` 8, clippy clean, the suite 3479/0, CI green incl. the server package built on Linux and Windows. A real two-machine run belongs to the FR-61 vmtest lane |
| P3-7f the mirror reconcile | done 2026-10-27 | #301, deployed `v20261027-8c533fb50751`. FR-20.70: a master can lose the record of its changes without losing data (an oplog that no longer reaches its token, a token that no longer parses, an invalidate, a captured collection DROPPED); its tailer raises the journal epoch and journals every document it HAS again, and what it deleted in the gap is in no row. Global refused the new epoch (`reconcile_required`) and the pump stopped the org: the mirror stalled for good, FR-20.70 unbuilt. Now global APPLIES the epoch's first page if it continues the chain from the watermark (the master holds the page global stands on, so its database did not go back: that is the re-seed's), and `mirror_state.reconcile {journalEpoch, since, deleted, kept[], head, doneAt}` follows it; the master drives an id pass (`services/biz/replication/reconcile.ts#mirrorReconcileTick`, every minute, at Full, for orgs whose journal is whole at an epoch above `repl_orgs.reconciledEpoch`, set at the FIRST seeding): `GET /api/node/v1/reconcile/ids?orgId=&coll=&after=` (EJSON, 1,000 a page, 50 a tick, only to the org's home at Full with no clone alarm, never the org's own document), each id journaled again (`rejournal`: as it is, or gone), the cursor kept in `repl_orgs.reconcile`, then `POST /reconcile/done {head}`; done once the watermark gets there (checked against the watermark as it is NOW). ⚠ No page deletes an issued sale (FR-20.51; `issued-sales.ts`): the copy keeps it, `sale_kept` alarm, on the reconcile's list. Numbering NOT locked; the move back waits while it runs (`mirror_live`); the Servers card says it (×4). Field test on lgrai.app 25/25 (scratchpad p3-7/verify-reconcile-cloud.ts + ui-step-reconcile.mjs): a stand-in's page of journal epoch 2 that did not continue the chain refused `diverged`, the one that did taken and the reconcile started, the move back waiting, the id pass (auditlogs 2, contacts 20, docfiles 2, files 2, invoices 1, users 1; another org's, no token, a malformed start refused 404/401/400), a contact and an issued sale tombstoned: the contact gone (404), INV-2026-00099 kept and still opening, an older epoch's word stale, the done report, the card's lines; cleaned up. Tests: `mirror-reconcile.flow` (7), real-process `move-e2e --reconcile` 28/28 (a captured collection DROPPED on a real master: epoch 2, the dropped tags gone from the copy, the unseen-deleted sale kept, numbering open), the other modes 29/39/43, the suite 3486/0, CI green. ⚠ A kept sale also holds a move back (the copy then differs); bringing it back is the audited import the re-seed's kept sales wait for. Not yet: on demand; after tombstones are pruned (nothing prunes them) |
| P3-7g a re-seed's kept sales into the books | done 2026-10-27 | #313, deployed `v20261027-190f65fbf8a8`. FR-20.71, FR-20.51: what P3-7d's row left as "Not yet". A re-seed keeps everything the server held at `<org>/docs/reseed/<move>.ndjson.zst`; issued sales only in it (printed by a till, held by a customer) are now brought into the books ON THE SERVER, once an org's admin asks on its status page (`GET /org/:orgId/server/kept`, `POST …/kept/:moveId/import`: admin, on the server only, for a re-seed that finished). `move/kept-import.service.ts` runs the kept file under the fenced import's rules (its run and source moved into a shared `Ctx`: `runId`, `source`, `isOurs`, `oursFilter`; behaviour unchanged): candidates are what the org no longer holds (read once, ids checked in batches of 1,000, this run's own earlier imports included so a cut run finishes); every non-draft invoice brought in and booked here (stock below zero if need be, the journal entry, the payments' entries), its till sessions journaled once all their sales are in, movements of their own that moved stock confirmed, and ONLY the contacts, products, categories and stores these name (an unnamed one could be a raw deletion after the restore point: counted, never resurrected); left for a person: `number_taken` (the AC 51 remedy), drafts, a sale naming what neither copy holds; what the copy holds never touched; numbering continues above. State in `NodeState` `kept-import:<moveId>` (lease 10 min), rows in `fenced_import_items` with the re-seed as the run, audited; the status page's "Kept by the re-seed" card (×4). Real-process `move-e2e --reseed` 58/58 (a sale issued after the disk went back, kept only in the file, brought in through the org's address; the contact deleted since stays deleted; the mirror follows). Field test on lgrai.app 5/5 (scratchpad p3-4/verify-kept-cloud.ts: the kept page 404 on lgrai.app, the request refused by the home gate for an org written on its server; cleaned up). Tests: `kept-import.flow` (4); fenced import/export unmodified and green |
| P3-2c dead letters | done 2026-10-27 | #302, deployed `v20261027-53e5835639d2`. FR-20.65: one document never stops an org's mirror. Global's apply sets aside a row it cannot write instead of refusing the page: an `_id` another org holds (found before the first attempt, one `$in` a collection, so an org copied under another id does not cost a retry per document), another org's unique value, or the document's own write error (never a transient one, `TRANSIENT_CODES`). They go to `mirror_dead_letters` (node state, in `NODE_STATE_MODELS`); the rest of the page applies and the watermark moves; more than 100 in one page fails it, to be sent again. An open one rides the org's next page acknowledgement as a `resend` once its wait is over (5 min, doubling to a day; a 10-minute lease once asked), and the page that writes or deletes it resolves it, whatever made that possible. The Servers page lists them (×4), and a move back waits (`mirror_whole`). Field test on lgrai.app 22/22 (scratchpad p3-7: `ft-setup-dl.ts` adds a contact under an id that is no org, `verify-deadletters-cloud.ts` + `ui-step-deadletters.mjs`, `ft-cleanup-dl.ts` deletes it only by its original org and name): the page with that `_id` applied without it and the watermark moved, the contact renamed beside it arrived, the Servers page listed it (UI), the move back waited; five minutes on the acknowledgement asked for it again, sent again it was set aside again with a longer wait and not asked for within the lease; the server's tombstone resolved it deleting nothing, and the move back was free; everything removed, the other org's document as it was (`foreignUntouched: 1`). Tests: `mirror-dead-letters.flow` (4), the `replication-pages` foreign case, the raw-write inventory, `move-e2e --reconcile` 32/32 with dead-letter checks, the full suite 3488 pass |
| P3-2c pacing | done 2026-10-27 | #303, deployed `v20261027-04bf4d711de1` (lgrai.app's half: the pong echoes the ping's number; the pacer itself reaches masters with the next server release). FR-20.52, FR-20.68: the mirror is paced on the shop's upstream, so a click never waits behind it. `packages/server/src/pacing.rs`, a delay-based (LEDBAT-like) controller measured on the interactive socket: while bulk has work it pings every 2 s, one at a time and numbered (global echoes `n`; a ping unanswered for 10 s is a 10 s sample); the base round trip is the least of ten one-minute buckets; over the 150 ms target the rate falls by a fifth (by half past 600 ms) at most once a round trip or two, under it it grows by a quarter only if bulk used two fifths of what it allowed (an idle line is no evidence); floor 8 KB/s; two minutes at the floor with the delay unmoved re-anchor the base (a slower route). Pieces are a quarter second of the rate (pages `maxBytes`, file chunks `length`, 16 KB–1 MB; an older API ignores both), and a token bucket spaces the frames in the pump's own task. `lgr-server status` shows `bulk.pacing`; `LGR_BULK_PACING=off` turns it off. Measured on real processes through ONE shared 64 KB/s upstream during a 3,000-document and 2 MB catch-up (`chaosProxy.uplink(Bps)`, one FIFO for every connection: a bloated router): a click's p50 4.7 s → 223 ms, p95 > 60 s → 559 ms (worst 758 ms), the catch-up 50 s → 59 s. Field test on lgrai.app (with P3-8a, below): a numbered ping got its number back, a nonsense one and a plain one none. Tests: Rust 167 (pacing 5, uplink 2), chaos-proxy, replication-transport, mirror-files, node-uplink, `mirror-e2e` 21/21 with the shared-uplink probe, `move-e2e` 29/29, 39/39, 43/43, 32/32 on the paced build, the full suite 3493 pass |
| P3-8a alarms | done 2026-10-27 | #304, deployed `v20261027-04bf4d711de1`. FR-20.99, FR-20.101: a master's alarms on lgrai.app, on the org's Servers page (a mirror's lag only that org's) and the sys-admin Nodes page (with link level and last backup), from `services/biz/node/node-alarms.ts`: the mirror over an hour behind while bulk is up (the head past the watermark AND no page for an hour: caught up is never lag), a backup over 26 h (none at all only a day after enrolment, and only for a server that writes an org), disk under 10 %, an oplog under seven days (only once it wraps: `mongod::OplogWindow` reads it as the administrator once the oplog is 90 % of its max size), fenced, a clock over ±2 min. A health frame older than ten minutes raises nothing. The frame gained `disk.totalBytes`, `oplogWindowSecs`, `clock` (global keeps `clockSkewSecs`, at receipt) and the API's `lastBackupAt` / `fenced` / `outboxQueued` (`master-health.ts`, through the control socket). ⚠ ui-shared had no export for `composables/useNodeAlarms`: building the UIs before pushing caught it. Field test on lgrai.app 11/11 (scratchpad p3-7: p3-3 `ft-setup.ts`/`ft-cleanup.ts` + `verify-alarms-cloud.ts` + `ui-step-alarms.mjs`): a stand-in's frame of 5 % disk, three days of oplog, a clock 5 min behind, a backup 30 h old and one fenced org raised exactly those five alarms with their measures, shown in words as chips on the Servers page; a healthy frame 20 s later cleared them; cleaned up. Tests: `unit/node-alarms` (8), `master-health.flow` (2), `node-uplink.flow`'s admin alarms, the full suite 3503 pass |
| P3-8b a master's own status page, Прил. 32, the digest's lines | done 2026-10-27 | #305, deployed `v20261027-20bd54e494c4`. FR-20.98, FR-20.50, FR-20.100. On the server itself, for the org's admins, offline above all: Settings → This server (`/settings/server`). The supervisor writes its status every 30 s to `state/status.json` (`status_file.rs`: atomic, the volume and the oplog's reach beside it), beside the node token, so the API finds it at `dirname(LGR_NODE_TOKEN_FILE)`. `server-status.ts` joins it to what the database holds of the org (its home, the journal head and lgrai.app's watermark from the last `/self`, the last backup, the outbox, fiscal devices, desktops online) and lists the Прил. 32 fields (т. 5, 7, 10–13) ready to copy, with the 7-day re-filing reminder (чл. 52з(1)); ⚠ the licence is projected to THIS org's (one server may hold several orgs). `GET /org/:orgId/server/status` (admin or `admin.settings`; 404 on lgrai.app) and `/server/here` (any member: whether to show the nav entry, 200 either way). The digest of an org written on its own server gains a `server` section, built only there: lgrai.app's copy, the last backup on the server, what waits for the internet, each red past FR-20.101's threshold (`unheard`, never right after a start; `mirror_lag`; `backup_stale`/`backup_none`, only once the org's home is 26 h old; `queued_old`), any of them keeping the day off "all clear". Field test on lgrai.app 6/6 (scratchpad p3-7: `verify-status-cloud.ts` + `ui-step-status.mjs`, p3-3 ft-setup/ft-cleanup): the probe says "not here", the route is 404 saying where the page is, no nav entry, the page points to Servers; cleaned up. On a real master `move-e2e` checks the supervisor's status file (30/30). Tests: `server-status.flow` (5), `digest-server.flow` (7), Rust `status_file`, the full suite 3515 pass |
| P3-8c a SUPTO version travels only once declared | done 2026-10-27 | #306, deployed `v20261027-b04cb1c3ee63`. FR-20.50, FR-20.101. `packages/config/src/supto.json` holds this source's SUPTO version (`"1"`) and the versions declared to НАП (none): JSON so the build host reads it with `jq` and the supervisor with `include_str!`; `config/supto` is its reading for the code. ⚠ `version` is bumped by hand in the commit that changes Прил. 29 functionality or the database structure (чл. 52в(3), (3а)); `declared` gains a version in the commit that records its declaration. NOT ENFORCED while nothing is declared (LGR is not on НАП's list yet); then a declared version travels, so does a build within the running version, and anything else waits, a release naming no version too. Masters: the release publishes `lgr-server-<v>.supto` beside its bundles and the home's `HOME.json` carries `supto`; global's update offer adds `supto {version, declared, enforced}` (declared-ness at read time against global's own build: a declaration needs no new release); the supervisor does not wake the helper for a release that waits (`update.suptoWaiting`, kept by global and raised as `supto_waiting`), and the helper applies the same rule and, after the download, checks the bundle's own `HOME.json` against the offer's claim. lgrai.app's deploys: `deploy-prod.sh`'s `supto_gate` reads the checkout's file and the pod's own copy (`kubectl exec … cat`; `SUPTO_RUNNING=<v>` when the pod cannot say) and refuses a build of an undeclared new version; a `--tag` redeploy is not gated; `jq` is now a preflight requirement. The status page shows the SUPTO version that runs, and Прил. 32 lists it. Field: this deploy's own log says "SUPTO version 1: nothing is declared yet, so nothing waits"; on lgrai.app 10/10 (scratchpad p3-7/verify-supto-cloud.ts + ui-step-supto.mjs: a stand-in's update held for SUPTO version 2 raised `supto_waiting` with the version, in words on the Servers page, the health kept `supto` 1 and `suptoWaiting` 2, the offer is 204 while nothing is promoted, a frame with nothing held cleared it; cleaned up). Tests: `unit/supto` (5), node-alarms (10), server-release.flow (4), server-status.flow, Rust supto (3) and 172 pass, the full suite 3523 pass |
| P3-8d an org's home record fails closed on lgrai.app | done 2026-10-27 | #307, deployed `v20261027-91922d168bbd`; the runbook step lgr-deploy#26. FR-20.3, AC 55. `homeOf` already derived a hold from the record (a missing row after a move, a row that disagrees with `homeEpochHighWater`); these are the holds global TAKES (`OrgHome.hold {reason, since, from, claim?}`, `services/biz/home/home-hold.service.ts`). `higher_epoch`: a master registered for the org reports, in its minute org-state report (now with each org's `epoch` and `state`), a newer home record than global's, i.e. global's database is older than the org's last move; global stops writing the org and the Nodes page raises `home_hold`. ⚠ Only an `active` row is a claim: during a move the master writes its row at the NEW epoch as `frozen` before global flips, and a hold then would break the flip's own precondition (found in review; a test and the field test check it). `dr_restore`: the runbook's step right after a Layer-1 restore (lgr-deploy `docs/BACKUP-RUNBOOK.md` §4 2b; Nodes page "Hold after a restore", `/api/admin/nodes/held/after-restore`) holds every org with a server, a high-water mark or a row; its home server reporting the same record releases it; a newer record, or an org homed on global, waits for a sys-admin, who releases (global's record stands, the high-water mark made to agree) or adopts (the server's claimed record, only from a server still registered) on the Nodes page. ⚠ Those routes take `:id`, never `:orgId` (the tenant guard and the home gate key on that name). Field test on lgrai.app 9/9 (scratchpad p3-7/verify-hold-cloud.ts, p3-3 ft-setup/ft-cleanup): a frozen row at epoch 5 held nothing; an active one held the throwaway org, a write was refused 409 "read-only here while its home is on hold", the Servers page raised `home_hold`, and every settling route answered 403 to an org admin; cleaned up (its hold row with the org). Tests: home-hold.flow (7), series-lock.flow (the report), the raw-write inventory (the two high-water writes listed), `move-e2e` 30/30 (it now also checks the real supervisor's status file, P3-8b) and `--promote` 43/43 on this build, the full suite 3529 pass |
| P3-8e where an inspector reaches the server | done 2026-10-27 | #312, deployed `v20261027-791712834fc1`. FR-20.47, Н-18 чл. 52и(1): every device of the СУПТО, servers included, reachable by an inspector "незабавно". On the server's status page an org's admin declares where the server stands (in the shop: inspected there; off the premises: a path is required) and the path: `tunnel` (the org's address, refused 409 without the Full link or an issued address), `overlay` (the roomler overlay) or `vpn` (the company's VPN), the last two with the address an inspector uses (`node/inspection.service.ts`, `NodeState` `inspection:<orgId>`, node state; `PUT /org/:orgId/server/inspection`, admin, on the server only, audited). lgrai.app's `/self` names each org's active address (`orgs[].address`), which is how the server knows the tunnel's. The Прил. 32 panel shows the path and a hint while it is undeclared, missing or no longer holds (×4). `docs/supto/FUNCTIONAL-DESCRIPTION.md` §13 is the on-prem variant FR-20.47 asks for. Real-process move-e2e 40/40, then 44/44 combined with #310/#311 (the real master declares the tunnel through its own address once `/self` names it). Field test on lgrai.app 19/19 (scratchpad p3-4/verify-tunnel-cloud.ts with `FT_SELF_ADDRESS=1`: `/self` names the throwaway org's address to the stand-in, plus the tunnel's 17 and FR-20.48's; cleaned up). Tests: `inspection.flow` (5) |
| P3-4a an org's address, `<label>.lgrai.app` | done 2026-10-27 | #308, deployed `v20261027-45d4b12fb025`. FR-20.72: `OrgAddress {label, orgId, state}` (requested, active, refused or retired), global's own record (node state, no `tenantPlugin`, never in a bundle). The label is the org's slug when requested (a rename does not move it): a DNS label of at most 63 characters, no punycode, not reserved (built-in list + `ORG_ADDRESS_RESERVED`), and at approval no record of its own in the zone (CNAME, MX, TXT, or an A that differs from a random label's: that one is the wildcard). Only an org whose licence includes on-prem. The org admin asks on the Servers page (`POST /org/:orgId/address`, in `GLOBAL_STATE_WRITES`); a sys-admin approves, refuses (with a reason, freeing the label) or retires on the Nodes page (`/admin/addresses/:id/…`). A label is issued once: the unique index covers requested, active and retired, and a retired address answers a notice for 12 months. "Sign in with LGR" returns a person only to an ACTIVE address of the server's orgs (`activeLabelsOf`). Field test on lgrai.app 7/7 (scratchpad p3-4: `ft-setup-addr.ts` makes a throwaway org with a pilot licence, `verify-address-cloud.ts` + `ui-step-address.mjs`): offered on the Servers page with its licence, requested, not twice, the card shows it requested with no button, nobody signed out sees it, the org's admin gets 403 on every sys-admin route; cleaned up. (A first run failed one UI check that compared Vuetify's upper-cased button text; the check now reads the DOM text.) Tests: `org-address.flow` (7) |
| P3-4b + P3-4c the tunnel: an org's address reaches its own server | done 2026-10-27 | #309, deployed `v20261027-2991e6c612f8`. FR-20.72–20.74, FR-20.78. **lgrai.app's side** (`portal-api/src/tunnel/`): a global-only `onRequest`, registered first, owns every `Host` `<label>.<ORG_ADDRESS_APEX>` (no lgrai.app hook, header or cookie runs on it). An active address of an org homed on a master registered for it is tunnelled; requested, refused, none, or homed on lgrai.app answer 404 like an unknown label; retired 410 for 12 months; the server not connected a static 503 notice, never a sign-in (FR-20.75). The edge (FR-20.78): global checks only that a credential is present (a non-empty bearer or `__Host-` cookie); without one only GETs outside `/api/`, `/api/auth/idp/*` and WebSocket upgrades pass, anonymous requests limited per address (600/min) and per client (120/min). The wire (`services/biz/tunnel/tunnel-frame.ts`): JSON `tun-*` control frames and binary `LGRT` data frames (64 KB) on the INTERACTIVE uplink of a trusted socket, a 256 KB credit window per stream each way, an HTTP stream idle 120 s closed (504), a GET or HEAD with no answer yet retried once after a link drop; request headers without hop-by-hop, `X-LGR-*` or forwarding headers, `Set-Cookie` without `Domain`. **The server's side** (`packages/server/src/tunnel.rs`): one task per stream to the API's loopback port, credit granted as the API takes the body and the answer sent within global's credit, a WebSocket with whole messages up to 1 MB; stamped exactly like a LAN request (`Source::Tunnel`), and the API answers an org address ONLY for the tunnel source (`front-guard.ts#isOrgAddressHost`). Real-process move-e2e 38/38 (a master-signed session reads and writes through the address while global refuses it, a forged stamp dropped, a 1 MB bundle whole, a WebSocket signs in on the master, 404 after the move back). Field test on lgrai.app 16/16 through the real internet, DNS, edge and TLS (scratchpad p3-4: `ft-setup-tunnel.ts` makes a throwaway org with an active address, `verify-tunnel-cloud.ts` registers a stand-in master that answers the tunnel's streams as `tunnel.rs` does, `ft-home-tunnel.ts` homes the org on it through ssh, `ft-cleanup-addr.ts` removes it all): the stand-in's page and its host-only cookie, the browser's public address and none of the client's stamps, the edge's 401 never reaching the server, a 1.5 MB upload and a 3 MB download, a WebSocket both ways (text + 200 KB binary), a refused one (1008), an unknown address 404, the offline notice once the stand-in goes; cleaned up. Tests: `tunnel.flow` (10), `tunnel.rs` (6), `front-guard` (+2) |
| P3-4d an address on any of lgrai.app's pods | done 2026-10-27 | #310, deployed `v20261027-83e0175719a5`. FR-20.73: a request to an org's address lands on whichever pod the edge picks; when the server's interactive socket is on another, that pod forwards it there. `tunnel/pod.ts`: where the other pods reach this one (`LGR_POD_ADDR`, else `http://<POD_IP or the first non-internal IPv4>:<PORT>`), recorded in the uplink's presence row (`NodePresence.podAddr`). `tunnel/forward.ts`: the holder is a fresh presence row (75 s), with no clone alarm, naming another pod; HTTP streamed both ways byte for byte (`decompress: false`), a WebSocket accepted here and opened there. `tunnel/hop.ts`: a forward is a hop, `X-LGR-Hop: <ts>.<HMAC>` over the time, the method, the Host, the path and `X-LGR-Hop-Client`, keyed from `JWT_SECRET`, valid 30 s; a hop has passed the edge, keeps the browser's address and is NEVER forwarded again; one that does not verify is the client's own request. Only an `offline` failure forwards (nothing of the request was sent). Real-process move-e2e 41/41 (a second global process on the same database, holding no socket of the master: a read, a write and a WebSocket sent to it reach the master through the pod that holds the link). Prod runs one replica, so the forward itself shows only during a rollout; field test on lgrai.app 17/17 (the tunnel's 16 again, and the presence row naming the pod that holds the socket, `http://10.244.x.x:4001`; cleaned up). Tests: `tunnel-forward.flow` (6) |
| FR-20.48 every audit entry says where it came from | done 2026-10-27 | #311, deployed `v20261027-a77c8f6aec82`. On a master `AuditLog.via` is `lan:<desktopId>` (a till, by its credential), `lan` (the shop's network without one), `tunnel` (the org's address) or `loopback` (the server's console and its own work: a tick, a job outside any request); lgrai.app records none. `front-guard.ts#requestVia` derives it from the front's stamps and the desktop credential; `api.ts`'s synchronous `onTransform` puts it in the request context; `audit-log.service#auditDoc` stamps it on every entry (none of the ~240 call sites changed); an explicit `via` wins, for a socket's own event (the fiscal bridge's takeover passes its socket's). The audit page names the till (`viaDesktop`, ×4). Real-process move-e2e 39/39 (a write through the org's address audited on the master `via: tunnel`). Field test on lgrai.app: its audit entries for the throwaway org carry no `via` (in P3-8e's 19/19). Tests: `audit-via.flow` (4) |
| P3-4e the edge: `*.lgrai.app` | done 2026-10-27 | lgr-deploy#27. `setup-nginx.sh` writes `org-addresses.lgrai.app.conf`: a `*.lgrai.app` vhost on the certificate lgrai.app already holds (its SANs include `*.lgrai.app`, to January 2027), proxying to the same NodePort, proxy buffering off both ways (the tunnel's credit is the back-pressure); exact names (`lgrai.app`, `www`, `qa`, `harvex`) keep their own vhosts and win. `setup-cloudflare-dns.sh` adds the `*.lgrai.app` A record, DNS-only like the rest (its duplicate check now URL-encodes the `*`). Applied 2026-10-27 after #309 was live: the two existing LGR vhosts byte-identical before and after, `nginx -t` clean, lgrai.app/www/ledgerops/qa and the other sites on the edge unchanged (harvex 502s, but its NodePort has no service in the cluster at all: unrelated), a random label resolves to the edge and answers the LGR 404 notice with valid TLS, `_dmarc` intact. ⚠ The record needs an LGR image with the router: delete it before rolling the app back past `v20261027-2991e6c612f8` (the vhost alone is harmless). The cert-manager / ingress-host-rule line of Part D.4 does not apply: the edge is the Docker nginx on mars, not an ingress |
| AC 51 a legal number issued twice | done 2026-10-27 | #320, deployed `v20261027-88303d3cc459`, migration `0010-invoice-number-clash` applied on prod. FR-20.51, FR-20.84: both documents of a number issued twice are in the books; the second carries `numberClash {withId, withNumber, source, at}` and the unique key is `{orgId, invoiceNumber, numberClash.withId}` (`invoice_number_unique`; a single nested subdocument, so ordinary invoices index as null and stay exactly as unique; a third never fits). The fenced and kept imports bring the second in flagged (`imported:number_clash`) instead of `number_taken`. "Prepare the correction" (`POST /org/:orgId/invoicing/number-clashes/:id/prepare`, `invoicing.write`; listed by `GET …/number-clashes`): a credit-note draft annulling the LATER document (by issue day, then the moment its number was issued) and its re-issue draft, both `stockSource.marker` `number_clash:<id>` (no stock moves), lines without `orderRef`, payments left on the annulled document; once, whichever document is named; a cash-sale pair is a person's. The Sales list's banner and dialog (×4). `move-e2e --promote` 59/59; prod field 12/12 (throwaway org: the key on the live collection, the routes, the drafts, the banner; removed). Tests: `number-clash.flow` (5), fenced/kept import flows |
| AC 49 the fiscal device as a witness | done 2026-10-27 | #327, deployed `v20261027-e8c007d61364`. FR-20.51: while legal numbering waits, `GET /org/:orgId/numbering/last-numbers` asks each active fiscal device for its last document (5 s) and sets it beside the last fiscal receipt this database recorded on it, with how many documents the device printed since; the `POST` keeps that in its audit entry; the Servers card shows it (×4). Evidence, never a lock or a floor: an Eltrade's 71h counts every document (reports, text receipts, the keyboard's), so a device ahead of the database is normal after a Z-report, and no LGR series steps with it; locking on the device wants the device. States `read`/`unsupported` (Tremol)/`not_connected`/`error`. Prod field 7/7 (throwaway org: numbering frozen, an unbridged device beside its recorded receipt, the Servers card, the recording, the audit entry; removed). Tests: `device-witness.flow` (3) |
| AC 14 the installers refuse a machine below the floor | done 2026-10-28 | #338, server-v0.1.2 (prerelease; supervisor and packages only, nothing to deploy on lgrai.app). FR-20.13: P1-2's machine check ran only at the supervisor's start, so the MSI and the .deb installed on any machine and the service then failed at every start. Now: the MSI runs `Preflight` from `lgr_server_msi.dll` (the package's `[lib]` cdylib, `src/msi.rs`, which compiles `preflight.rs` in as it is, so that file stays a leaf) as an IMMEDIATE custom action before InstallInitialize, and speaks through `MsiProcessMessage` (every verdict to the log, the refusal in a message box when there is a UI; an EXE action could only fail with the generic 1722). The .deb's `preinst` mirrors the checks in shell, held equal to the Rust constants by `the_preinst_mirrors_the_checks`. Both run on a first install only. With it: `MIN_USABLE_RAM` 3.25 GiB, since "4 GB of RAM" never reads as 4 GiB (a 4096 MB guest reads 3.8 GB); the supervisor refuses to start only where running is impossible or unsafe (`blocks_start`: cpu, location, vc-runtime) and warns below the memory and disk floor, so a master whose disk drops under 20 GB free keeps running; and the two deliberate refusals report Win32 errors whose event-log text is true (exit 7 used to read "The storage control blocks were destroyed"). Field (T-3, on the signed release): `master-{win11,ubuntu}-{noavx,2gb}` refused with the reason, nothing installed; `master-{win11,ubuntu}-4gb` 8/8. On 0.1.1 three of those four installed and left everything behind (the fourth, Windows without AVX, first booted on the masked CPU with 0.1.2), and both 4 GB machines failed their memory check |
| every other step | not started | — |
