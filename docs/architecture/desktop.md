# LGR Desktop — architecture

**Status:** a **server-mode client**, built. Local mode was removed on 2026-09-29 (FR-14.34).
What is still open is listed under [Open](#open), each item with its own issue since
[gjovanov/lgr#150](https://github.com/gjovanov/lgr/issues/150) closed on 2026-11-30.

Specification: [`docs/fr/FR-14-lgr-desktop-app-server-mode.md`](../fr/FR-14-lgr-desktop-app-server-mode.md)
· Tracking: [gjovanov/lgr#57](https://github.com/gjovanov/lgr/issues/57)

## What it is

A Tauri 2 shell, and nothing else. It has **exactly one mode: it opens the LGR cloud app.**

```
┌────────────── LGR Desktop (per OS user) ──────────────────┐
│  Shell (Rust, Tauri 2) — the whole app                    │
│   · tray · single instance · deep links · updater         │
│   · registration + desktop key in non-roaming storage     │
│   · native fiscal bridge: owns serial ports, speaks the   │
│     /ws/fiscal-bridge protocol as the registered desktop  │
│   · windows:  main (Overview, Settings…)  ·  lgr-web      │
│                                                           │
│   lgr-web ── https://lgrai.app/<startPath>                │
│              no IPC, the portal's own sign-in             │
└───────────────────────────────────────────────────────────┘
        no sidecar · no Bun · no SQLite · no local data
```

The shell's own pages (`packages/desktop-ui`) are bundled into the binary, so they work with no
network. Everything else is the cloud app, served by the cloud.

## What it adds over a browser tab

- a **native fiscal bridge** that owns the till's serial port — Web Serial exists only in
  Chrome/Edge, and gives a COM port to one tab at a time;
- **autostart with open-on-launch**, so a till is back on the POS by itself after a power cut;
- **auto-update**, a tray, and a redacted diagnostics bundle;
- **registration**, which makes every desktop a known, revocable machine of its org.

## Packages

| Package | What it is |
|---|---|
| `packages/desktop` | the Tauri 2 shell (Rust), `src-tauri/src/` |
| `packages/desktop-ui` | the shell's five Vue views: Overview · Settings · Onboarding · Logs · Diagnostics. Built by the root `bun run build`. |

Nothing else. The desktop talks to the same unified API as the browser.

## How the parts work

### Opening the app (FR-14.13, FR-14.15–14.17)

The Overview's **Open LGR** opens the `lgr-web` window at the configured server and start path
(`web.rs`). A setting opens the system browser instead (`settings.rs`).

- **No auth handover.** The user signs in inside `lgr-web` with the portal's normal login, and the
  session lives in the webview's profile. No token, cookie or code passes from the shell into the
  page.
- **No IPC.** `lgr-web` appears in no capability (`capabilities/default.json` lists only `main`),
  so an `invoke` from the cloud app is refused.

### Provider sign-in (FR-14.14)

OAuth leaves the webview:
1. The shell opens the provider flow in the system browser, with its desktop id and a PKCE
   challenge (`/api/oauth/:provider?desktop=…`, `oauth.controller.ts`).
2. The browser hands a one-time code back through the `lgr://login` deep link.
3. The shell redeems it in `lgr-web` with the verifier, which it keeps only in memory
   (`web.rs#finish_desktop_oauth`).

An `lgr://login` that this shell did not start is refused, because no verifier is waiting for it.

**A master's "Sign in with LGR"** (FR-20.39, [nodes.md](nodes.md#sign-in-with-lgr-fr-2039)) takes
the same road. Its page heads for lgrai.app's `/idp/authorize`, and neither its PKCE verifier nor
the loopback proxy's launch cookie would survive the system browser:
1. The shell takes the navigation over (`web.rs#start_master_idp`). The system browser gets the
   page's `client_id` and `state`, the redirect `lgr://login` and the SHELL's challenge; the page's
   own redirect and challenge are dropped.
2. The code comes back with its state as `lgr://login?code=…&state=…`.
3. `lgr-web` finishes on `/auth/idp/desktop#code=…&verifier=…` (`IdpDesktopView.vue`), on the
   window's own origin, the proxy's. The master's address is one the webview does not trust.

⚠ A flow is armed only when the authorize page is on the global the master names
(`GET /api/auth/idp/config`, asked with the desktop's token). A link of the same shape anywhere
else opens as an ordinary external link: armed, it would hand another site the shell's challenge,
and that site could send back a code for its own account (a login CSRF).

### Registration (FR-14.18–14.23)

- **Enrolling.** An admin with `admin.settings` issues a one-time enrollment code or a reusable
  enrollment key on `/settings/desktops` (`/api/org/:orgId/desktops/enrollment-codes`,
  `/enrollment-keys`).
- **The desktop's credential.** The shell generates an Ed25519 keypair and enrolls
  (`POST /api/desktop/v1/enroll`, `enroll.rs`, `identity.rs`). It then exchanges a signed client
  assertion for a 15-minute access token (`POST /api/desktop/v1/token`,
  `config.desktop.tokenTtlSec`).
- **Where the key lives** is non-roaming storage (`keystore.rs`):
  - on Windows, DPAPI-sealed under `%LOCALAPPDATA%`;
  - on macOS and Linux, a `0600` file for now, which the Overview flags (FR-14.30).

  Settings never hold a credential, so a copied settings file yields nothing.
- **Presence** is `/ws/desktop`, authenticated by its first message and closed after 10 s
  otherwise (`presence.rs`). The Overview's connection chip reads it.
  - The hub calls a desktop **online** only with a socket AND a heartbeat (every 30 s) in the last
    75 s; **stale** ("Not responding") when it was heard from within 90 s; **offline** after that
    (`presenceOf`).
  - ⚠ A socket alone proves nothing. A till whose cable is pulled leaves its socket open on the hub
    until the edge times it out (300 s): the first field lane watched a cut desktop read online for
    four minutes. Now it is offline within 90 s of the cut.
  - The hub sends every authenticated socket a `desktop:tick` every 15 s. A shell up to 0.1.6 sends
    its heartbeat only when its blocking read returns, so without the tick its heartbeats came at
    Bun's idle-ping cadence and a connected till read stale (#339).
  - **The shell keeps its own clock** (#328): reads wait at most 5 s, the heartbeat goes every 30 s
    whatever arrives, and a link that has said nothing for 75 s is dead (`presence::next`). It logs
    "the server said nothing for 75 s" and reconnects on the backoff. A dead TCP connection never
    errors by itself: before this the shell sat in `read()` through a four-minute cut, silent.
  - ⚠ **That wait is on the socket, never a receive timeout** (`socket.rs`, #811). On Windows a
    blocking receive that times out as data arrives fails with error 997 and loses that data. So
    the socket is non-blocking and the loop waits for it with `WSAPoll` (`poll` elsewhere), after
    reading what tungstenite and the TLS layer already hold. Sends stay blocking. Presence and the
    fiscal bridge share this code. Up to desktop 0.1.13 both read with a receive timeout and read
    again when it ran out.
  - When the link ends, the log says what ended it: `presence: the server did not answer; retrying
    with backoff (<the error>)`.
- **The assignment follows the desktop** (#328). `PUT /self`, which the shell sends after every
  reconnect, answers with the start path and fiscal device ids an admin has assigned NOW. The shell
  learned them only at enrollment before, so a desktop enrolled with a one-time code always opened
  `/`.
- **Ephemeral desktops** (FR-14.19, #328). An enrollment KEY (43 base64url characters, pasted in
  the code field or in `lgr://enroll?key=`) is sent as `enrollmentKey`, never normalised as a code.
  - The desktop is ephemeral, and on a clean shutdown (a Quit, or Windows ending the session) it
    sends `DELETE /self` and forgets the registration.
  - ⚠ Never on a restart into an update or a re-point (`RESTARTING`), and never from a second
    instance (`should_unregister`).
  - The hub's reaper removes a row a desktop could not delete in time.
- **The Desktops page** lists, revokes, rotates and updates desktops (`desktop.controller.ts`).
  Revoking or rotating a key drops that desktop's fiscal bridge from the server side.
- **The version floor.** Below `DESKTOP_MIN_VERSION`, the token exchange answers 426
  `desktop_outdated`. The Overview then shows "update required" and keeps the registration.

### Which server it trusts (FR-20.29, FR-20.31)

Everything the shell sends to its server goes through one client per server (`trust.rs`):
enrollment, tokens, `/self`, the update manifest and download, presence, and the fiscal bridge.
- **lgrai.app**, like any name a public CA can vouch for, is trusted through the OS store and
  reached through the machine's proxy, so a TLS-inspecting middlebox whose root came by GPO works.
  `sysproxy.rs` decides the route for every call, sockets included (tunnelled with `CONNECT`): the
  desktop's proxy override, else a proxy environment variable, else Internet Options as the window
  reads them, WPAD and PAC first (FR-14.32, lgr#1014). A proxy the shell cannot use (no answer, or
  a Windows sign-in) is passed over for ten minutes and the calls go straight out, as before.
- **An LGR Server on the shop's network** (a master, FR-20) is trusted by the CA it was paired
  with and nothing else: no OS store and no proxy. Every request and WebSocket upgrade to it also
  carries the desktop's token in `X-LGR-Desktop-Token`, which its LAN listener asks for.
- **Pairing with a master.** The onboarding asks the server for its CA (`/__lgr/ca.pem`), then
  checks it against the fingerprint the registration link carries. For a code typed by hand, a
  person compares six words with the ones the master's Desktops page shows. The pin is kept in the
  settings, and the Overview shows its six words.
- **A pin only applies to an address no public CA can certify:** a LAN address, a single-label
  name or a `.local` name. So a forged registration link can never make the shell trust someone
  else's certificate for lgrai.app.
- **The window and a master (FR-20.32).** The webview trusts only the OS store, so it cannot load a
  master directly. It loads `http://127.0.0.1:<port>` instead, and a proxy in the shell (`proxy.rs`)
  forwards each request to the master over the pinned connection, adding the desktop's token.
  - Only the window gets in. The proxy checks the `Host` header, and a per-launch secret the window
    receives at `/__lgr/boot` as an `HttpOnly` cookie.
  - The port stays the same for the installation, so sessions survive a restart. When the desktop
    moves to another server, the window's storage is cleared before the new server's first page.
  - When the master does not answer, the window shows the shop server by name. If the outage
    lasts, it also points to the paper receipt book (FR-20.33).
- **Finding a master (FR-20.28).** A master advertises itself on the shop's network (DNS-SD,
  `_lgr-server._tcp`), and the onboarding lists what answers under "On this network". A listed
  server is checked exactly like a typed address.
  - A master whose address changes (DHCP) is found again by the certificate the desktop pinned.
    The desktop moves to the new address only once its pinned connection succeeds there.
  - Multicast is often blocked, so an address can always be typed instead.
- **Following the org to its master (FR-20.82).** When an org moves from lgrai.app to its master,
  lgrai.app tells each of its desktops where the master answers and which CA to pin there
  (`desktop:repoint` on the presence socket). The shell follows only an instruction signed by a
  key built into it (`config/src/repoint-keys.json`, checked in `repoint.rs`), for this desktop
  and its org, with an epoch above the last one it followed. It then checks the master's CA
  against the pin exactly as a pairing does, keeps the new server and pin, and restarts into
  them. It keeps its id and its key: its registration moved with the org.
  - ⚠ The signature matters because lgrai.app is reached through the OS store: a TLS-inspecting
    middlebox the machine trusts could otherwise send the till to a server of its own.
  - A restart rather than a switch in place: the fiscal bridges hold the till's ports, and a move
    needs every till closed anyway.
  - When it cannot follow (the master does not answer from here, its CA does not match), the
    Overview says so and offers to pair; lgrai.app sends the instruction again at the next
    connection. When lgrai.app cannot say where the master answers, it only says the org moved.
  - **Back to lgrai.app (FR-20.80).** When the org moves back, its master hands each desktop an
    instruction lgrai.app signed for it, with no pin. The shell follows it only to the cloud built
    into it: the machine's trust store vouches for lgrai.app, and no instruction can name another
    server. It drops the master's pin, keeps its id and key, and restarts into lgrai.app.

### Native fiscal bridge (FR-14.26, FR-14.27)

The shell opens the till's serial port and speaks the `/ws/fiscal-bridge` protocol as the
registered desktop (`bridge.rs`).
- **The hub keeps the logic.** The fiscal drivers and УНП allocation stay on the hub. The shell
  only moves bytes and finds frame boundaries (`framing.rs`), the same way as the browser's Web
  Serial relay.
- **Which devices it bridges.** A fiscal device with `connectionType: 'desktop'` is bridged by a
  registered desktop. `connectionParams.bridgeDesktopId` can pin it to one.
- **Why Rust carries the bytes:** Bun with `serialport` on Windows writes to the port but never
  receives from it.
- **Its link to the hub.** A quiet hub is pinged after 20 s and given up after 60 s (#591).
  - The socket is read as presence's is (`socket.rs`, #811, above). Here the frame that arrives
    after a quiet spell is a sale's first command, and a receive timeout that lost it had the hub
    save the sale without its receipt.
  - A bridge that had registered starts its backoff over when its link breaks, so its first retry
    comes after 2 s whatever happened earlier (#811, as presence since #741).
  - Its log line says what ended the link: `bridge: <device> disconnected (device <id>), retrying:
    <the error>`.

### Updates (FR-14.28, FR-14.29)

The shell asks the hub for a manifest (`GET /api/desktop/v1/update`). `update.rs` decides whether
the offer is an upgrade and whether now is a safe moment. `install.rs` then installs it, but only
after two checks against anchors compiled into the binary:
1. **minisign**, against `updater.pub`;
2. **the platform's signature:**
   - on Windows, Authenticode with publisher `G ROX LTD`;
   - on macOS, Developer ID team `4TG7586MY5` and notarisation.

**What can self-install:**
- the Windows per-user (NSIS) build;
- macOS, where the user can write the app's folder.

**What can't:** the per-machine MSI never self-installs, and the hub offers no manifest for
Linux.

**When it installs** (`update.rs`):
- at once when the till is free. While it is in use (a fiscal command in flight, or one in the
  last 10 minutes) the install is deferred, and the eighth attempt goes through anyway.
- ⚠ **The force-through overrides "a command ran recently", never "a command is running"**
  (lgr#1000). Every path (the Install button, the loop's check, a promise) passes `decide` whether
  a command is in flight (`BridgeState::is_busy`), and in flight it defers at any count. Right
  before the installer replaces the app, `install.rs` gives the bridge a quit's bounded wait
  (`wait_until_idle`, 10 s); a command still running then stops the install
  (`fiscal_command_in_flight`, which a promise retries). Up to 0.1.15 only the promise checked,
  and the button's or the loop's eighth attempt could restart a till mid-command.
- ⚠ **A deferral is a promise the shell keeps** (lgr#976). It is kept in `update-request.json`,
  beside the crash-loop record `update-state.json`. The update loop's 15 s tick carries it out,
  with automatic updates on or off, and never while a command is in flight. The Overview shows it
  until it installs or is withdrawn, and says why it was withdrawn:
  - it is a day old;
  - it failed three times in a row;
  - it met a refusal that cannot change, such as `no_update_offered`;
  - automatic updates were switched off. This withdraws only the loop's own promise: a pressed
    Install stands.
- Before 0.1.15 a deferred press was dropped when automatic updates were off, although the
  message said it would be retried.

**When an update does not start** (lgr#999, `update.rs`, `rollback.rs`):
- Before installing Y, `install.rs` keeps the running version X's installer and its `.sig` in the
  shell's local folder (`last-good_<X>…`), beside `update-state.json`. X was normally kept when it
  was itself installed. Where it was installed by hand, both are fetched by version from the hub
  (`/api/desktop/download/<X>/<file>`) and verified before they are kept. Y's verified bytes are
  kept as `candidate_<Y>…` and become the last good installer once Y reaches `shell_ready`.
- ⚠ If X's installer cannot be kept, the update still installs, and the hub is told that no
  rollback was kept: never worse than before #999.
- A start is counted at the top of `main()`, before anything else, while the running build is the
  one on trial, so a build that dies in setup or in a plugin's init counts too. On the third start
  in a row without the UI, X's kept installer is verified again exactly as an update is (minisign
  against `updater.pub`, its `file:` naming X's installer, then Authenticode) and run per-user and
  silently: `<installer> /S /UPDATE /R`, through `CreateProcess`, which fails rather than asks when
  an installer wants elevation. The Tauri NSIS template installs over the newer build (it allows
  downgrades by default and asks nothing under `/S`), closes this user's running app, and starts
  the installed one again (`/R`).
- Y is then refused on that machine: not offered or installed again until a newer release appears.
- The hub is told once, on `PUT /api/desktop/v1/self` (`updateRecovery`), and the shell keeps the
  report until the answer says `updateRecovery: 'received'`. A crash loop that cannot be rolled
  back is reported before the build starts, so a build that dies before its presence loop still
  reports it. The Desktops page shows it under the version: "Rolled back from Y to X", "Crash loop
  on Y: reinstall needed" (the tooltip says why), or "No rollback kept for Y". The hub keeps it
  only while it describes the build the desktop runs.
- ⚠ **Report only**, no rollback: the per-machine MSI (it never installs anything itself), macOS
  and Linux, a kept installer that fails its checks, and a rollback that did not take (the refused
  build started again). Whoever manages the machine reinstalls.
- ⚠ 0.1.15 keeps nothing, so a crash loop of the update installed over it can only be reported.
  A desktop behind a master cannot fetch an installer it did not keep: a master serves only the
  release it holds.

### Status and diagnostics

- **`--status-json`** (FR-14.5): one machine-readable line, with no credential (`status.rs`).
- **A redacted diagnostics bundle** (FR-14.10, `diagnostics.rs`).

## Open

FR-14's follow-ups, moved out of [#150](https://github.com/gjovanov/lgr/issues/150) on 2026-11-30:
- crash-loop rollback ([#999](https://github.com/gjovanov/lgr/issues/999)): built in the shell and
  the hub, not yet proven on a real Windows guest (the vmtest lane is still to come);
- the first real self-update: the Mac self-update
  ([#1001](https://github.com/gjovanov/lgr/issues/1001)); the unattended N-1 → N update is left to
  the lane of [gjovanov/lgr-deploy#145](https://github.com/gjovanov/lgr-deploy/pull/145) on the
  first release after 0.1.15;
- install scopes: the corporate lane, AppLocker and the standard-user MSI
  ([gjovanov/lgr-deploy#148](https://github.com/gjovanov/lgr-deploy/issues/148));
- macOS and Linux parity, an OS key store in place of the `0600` file among it:
  [#1001](https://github.com/gjovanov/lgr/issues/1001);
- fiscal receipts through the desktop, and a tab refused the port:
  [#451](https://github.com/gjovanov/lgr/issues/451).

## What was removed, and why it is not coming back

The 2026-03 prototype was an **offline-first** app: a compiled `desktop-api` Bun sidecar over
SQLite (`dal-sqlite`), plus `packages/sync` for LAN peer-to-peer replication. It was dropped on
2026-09-28 after review, and deleted rather than left to rot, because:

- the sidecar started **without `JWT_SECRET`**, so it signed local tokens with the committed
  `'lgr-dev-secret'`, and first run created **`admin` / `admin123`**, logged it in plain text,
  pre-filled it on the login form and **printed it in the release notes**;
- `packages/sync` was imported by nothing;
- `desktop-ui` mounted ~50 routes importing views out of six other UI packages, and was **not in
  `bun run build`**, so it bit-rotted: a deleted view broke its build unnoticed from 2026-08-22 to
  2026-08-26.

⚠ `packages/dal` and `packages/dal-mongo` **stay**. The DAL interface is still what the
repository tests in `packages/tests/src/dal/repos` exercise; only the SQLite implementation went.

Offline operation came back as a different design, an on-prem server per org rather than a
desktop replica: FR-20 ([#159](https://github.com/gjovanov/lgr/issues/159)), and
[nodes.md](nodes.md) for what exists of it today.
