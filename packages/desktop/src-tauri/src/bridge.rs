//! C18 — the native fiscal bridge (FR-14.26, FR-14.27).
//!
//! The shell opens the till's serial port and speaks **the existing bridge protocol** to the hub
//! as the registered desktop: `fiscal:bridge:register`, `fiscal:command`, `fiscal:response`,
//! base64 frames, and the `protocol: 'isl'` + `timeoutMs` framing the Web Serial relay
//! implements. This is why the desktop exists at all, beyond a tab with autostart:
//!
//!  · "Failed to open serial port" means another **tab** holds it. The 2026-09-28 memory records
//!    a Saturday tab holding COM4 for **33 hours**;
//!  · **WKWebView and WebKitGTK have no Web Serial at all**, so without this there is no fiscal
//!    path on macOS or Linux.
//!
//! ⚠ **The byte transport is Rust, never Bun.** Bun + `serialport` on Windows opens the port and
//! writes, but **never delivers received bytes** — that made the Eltrade A3 look dead for two days
//! in September (C18 trap 1). Do not "simplify" this into a script.
//!
//! ⚠ **The protocol drivers stay on the hub** (`packages/fiscal/src/isl-frame.ts`, `eltrade.ts`,
//! `tremol.ts`) and УНП allocation stays there too (`generateUNP`). This module moves bytes and
//! finds frame boundaries (`framing.rs`); it never retries, reorders or interprets a frame.
//! Eltrade REPLAYS a same-SEQ frame instead of executing it, so a transport that helpfully resent
//! one would turn a second sale into a repeat of the first (trap 4).
//!
//! ⚠ **One thread per device, blocking.** Commands on one port must be serialized — two frames
//! sharing a serial line is the one thing the protocol cannot survive — and a blocking read that
//! only continues when the exchange is done is the simplest thing that guarantees it. The shell
//! has no async runtime (local mode took tokio with it), and a socket that is idle between sales
//! does not justify adding one.

// ⚠ No `std::io::{Read, Write}` import: `serialport::SerialPort` has `Read + Write` as supertraits
// and brings their methods with it. Importing them too is an unused-import warning, which
// `ci.yml`'s clippy `-D warnings` treats as an error.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use tungstenite::Message;

use crate::framing::{Collect, HeuristicCollector, IslCollector};
use crate::socket::HubSocket;
use crate::wake::{Wake, Woke};
use crate::{enroll, presence};

/// ISL read budget. Mirrors `useFiscalBridge.ts` so both bridges give the hub the same answers.
const ISL_FIRST_BYTE_MS: u64 = 2_500;
const ISL_IDLE_MS: u64 = 8_000;
const ISL_DEFAULT_BUDGET_MS: u64 = 30_000;
/// Above this (Z-report, fiscal-memory reports) the budget is waited out without idle limits.
const ISL_LONG_COMMAND_MS: u64 = 60_000;
/// The heuristic (Datecs/Tremol) path's fixed budget, as the browser relay uses.
const HEURISTIC_BUDGET_MS: u64 = 30_000;

/// How long a single serial read may block before the loop re-checks its budget.
const SERIAL_READ_SLICE: Duration = Duration::from_millis(100);
/// How long the loop waits for the hub before it looks at `stop` and its clock again.
///
/// ⚠ A wait on the socket, never a receive timeout (`socket.rs`, lgr#811): on Windows a receive
/// that times out as the hub's frame arrives loses that frame, and here the frame is a command.
const WS_READ_SLICE: Duration = Duration::from_millis(500);

/// #591 — once the hub has said nothing for this long, the bridge asks it (`ping`, which the hub
/// answers `pong`), and asks again as often while it stays quiet.
pub const PING_AFTER: Duration = Duration::from_secs(20);
/// A hub that has said nothing for this long is gone, whatever the socket says: two pings went
/// unanswered. Presence waits 75 s (`presence::SILENT_AFTER`); this is the path a cashier waits on.
pub const SILENT_AFTER: Duration = Duration::from_secs(60);

/// How long a quit, a restart or an update's installer waits for a fiscal command in flight
/// (FR-14.6, lgr#1000).
pub const EXIT_WAIT: Duration = Duration::from_secs(10);
const PING: &str = r#"{"type":"ping"}"#;

/// What the bridge's loop does next, about the link (the commands are the hub's business).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Wait for the hub (one `WS_READ_SLICE` at most).
    Listen,
    /// The hub has been quiet: ask it.
    Ping,
    /// The hub has been quiet past `SILENT_AFTER`: give the connection up, and `run` connects again.
    Dead,
}

/// The loop's decision from how long ago the hub was last heard and the last ping went.
///
/// ⚠ Pure and tested, like `presence::next`. Until #591 the bridge only ever read: a connection that
/// died without a close (a master's update on Windows, #590; a power cut; a dropped link) read
/// nothing, never failed, and the till printed nothing until LGR Desktop was restarted, while
/// presence, which has a deadline, was back within seconds. Dead wins over a ping: only a new
/// connection can tell whether the hub is back.
fn next(since_heard: Duration, since_ping: Duration) -> Next {
    if since_heard >= SILENT_AFTER {
        Next::Dead
    } else if since_heard >= PING_AFTER && since_ping >= PING_AFTER {
        Next::Ping
    } else {
        Next::Listen
    }
}

/// Set once this desktop learns it is revoked — every bridge thread then lets its port go.
///
/// ⚠ **Process-global, deliberately.** Revocation is discovered in two very different places: the
/// presence socket (which has the `AppHandle`) and `mint_token` deep inside `enroll.rs` (which has
/// nothing). `mark_revoked` documents the order "say so, **stop the bridge**, delete the key", and
/// that promise has to hold from BOTH, so the flag cannot live in `AppState`. A revoked till that
/// kept printing because the refusal happened to arrive on the wrong code path is the exact
/// failure this guards.
///
/// ⚠ One-way. Nothing clears it: a desktop that has been revoked re-enrolls by restarting, and a
/// resettable flag is one mis-ordered call away from a revoked till printing again.
static HALTED: AtomicBool = AtomicBool::new(false);

/// Stop every bridge, now and for the life of the process (FR-14.22).
pub fn halt() {
    HALTED.store(true, Ordering::SeqCst);
}

/// Has this desktop been revoked?
pub fn halted() -> bool {
    HALTED.load(Ordering::SeqCst)
}

/// A device this desktop may bridge, as `GET /api/desktop/v1/fiscal-devices` describes it.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct AssignedDevice {
    pub id: String,
    #[serde(rename = "deviceNumber")]
    pub device_number: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub manufacturer: String,
    /// `None` when an admin has not said which port — nothing to open, and we say so.
    pub port: Option<String>,
    #[serde(rename = "baudRate", default = "default_baud")]
    pub baud_rate: u32,
}

fn default_baud() -> u32 {
    115_200
}

/// What the Overview's fiscal-devices card shows per device (FR-14.17, C09).
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeviceReport {
    pub id: String,
    #[serde(rename = "deviceNumber")]
    pub device_number: String,
    pub name: String,
    pub port: Option<String>,
    /// `idle` · `printing` · `opening` · `in_use` · `unassigned` · `no_port` · `error` · `offline`
    pub state: &'static str,
    /// Seconds since the last completed command, so the card can say "last used 2 min ago".
    #[serde(rename = "lastCommandSecsAgo")]
    pub last_command_secs_ago: Option<i64>,
    #[serde(rename = "lastError")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLink {
    Offline,
    Opening,
    Idle,
    Printing,
    /// The hub refused us because something else holds the device (`bridge_in_use`).
    InUse,
    /// Not in this desktop's assignment any more (`device_not_assigned`).
    Unassigned,
    /// No serial port configured for it.
    NoPort,
    Error,
}

impl DeviceLink {
    fn as_str(self) -> &'static str {
        match self {
            DeviceLink::Offline => "offline",
            DeviceLink::Opening => "opening",
            DeviceLink::Idle => "idle",
            DeviceLink::Printing => "printing",
            DeviceLink::InUse => "in_use",
            DeviceLink::Unassigned => "unassigned",
            DeviceLink::NoPort => "no_port",
            DeviceLink::Error => "error",
        }
    }
}

struct DeviceInner {
    device: AssignedDevice,
    link: DeviceLink,
    last_command: Option<Instant>,
    last_error: Option<String>,
}

/// Bridge state the rest of the shell reads (C08's Quit, C13's deferral, C09's card).
#[derive(Default)]
pub struct BridgeState {
    /// Commands being relayed RIGHT NOW, across every device.
    ///
    /// ⚠ A counter, not a bool: a two-device till can be mid-print on one port while the other
    /// is idle, and Quit must wait for both.
    inflight: AtomicUsize,
    devices: Mutex<Vec<DeviceInner>>,
}

impl BridgeState {
    /// Is a fiscal command in flight? C08's Quit waits on this (FR-14.6).
    pub fn is_busy(&self) -> bool {
        self.inflight.load(Ordering::SeqCst) > 0
    }

    /// Wait for the command in flight to finish, at most `bound`. True when nothing is in flight.
    ///
    /// ⚠ Bounded. "Wait for the bridge" must never become "never quit": a stuck bridge would
    /// otherwise leave a window nobody can close. What a caller does past the bound is its own
    /// rule: a quit goes anyway and says so, an update does not install (lgr#1000).
    pub fn wait_until_idle(&self, bound: Duration) -> bool {
        let until = Instant::now() + bound;
        while self.is_busy() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }

    /// Seconds since the most recent completed command on any device, if there has been one.
    pub fn secs_since_last_command(&self) -> Option<i64> {
        let devices = self.devices.lock().ok()?;
        devices
            .iter()
            .filter_map(|d| d.last_command)
            .map(|t| t.elapsed().as_secs() as i64)
            .min()
    }

    /// Is the till in use, for C13's update deferral (FR-14.28)?
    ///
    /// ⚠ **`Busy`, never `MidReceipt`.** `MidReceipt` is not derivable here and must not be
    /// guessed: knowing a fiscal receipt is OPEN means reading the command stream, and this module
    /// deliberately does not interpret frames — the drivers on the hub do. Reporting `Busy` is the
    /// truthful answer a pure transport can give, and it is the stricter one for the first
    /// `MAX_DEFERRALS` attempts; what it loses is the absolute never-interrupt guarantee at the
    /// force-through limit. Closing that needs the HUB to tell the shell a receipt is open, which
    /// is a protocol addition, not a thing to infer.
    pub fn till_state(&self) -> crate::update::TillState {
        if self.is_busy() {
            return crate::update::TillState::Busy;
        }
        match self.secs_since_last_command() {
            Some(secs) if secs < crate::update::BUSY_WINDOW_SECS => crate::update::TillState::Busy,
            _ => crate::update::TillState::Idle,
        }
    }

    /// What C09's Fiscal devices card renders.
    pub fn report(&self) -> Vec<DeviceReport> {
        let Ok(devices) = self.devices.lock() else { return Vec::new() };
        devices
            .iter()
            .map(|d| DeviceReport {
                id: d.device.id.clone(),
                device_number: d.device.device_number.clone(),
                name: d.device.name.clone(),
                port: d.device.port.clone(),
                state: d.link.as_str(),
                last_command_secs_ago: d.last_command.map(|t| t.elapsed().as_secs() as i64),
                last_error: d.last_error.clone(),
            })
            .collect()
    }

    fn register_device(&self, device: AssignedDevice) {
        if let Ok(mut devices) = self.devices.lock() {
            let link = if device.port.is_some() { DeviceLink::Opening } else { DeviceLink::NoPort };
            devices.retain(|d| d.device.id != device.id);
            devices.push(DeviceInner { device, link, last_command: None, last_error: None });
        }
    }

    fn set_link(&self, device_id: &str, link: DeviceLink, error: Option<String>) {
        if let Ok(mut devices) = self.devices.lock() {
            if let Some(d) = devices.iter_mut().find(|d| d.device.id == device_id) {
                d.link = link;
                // ⚠ An error is CLEARED on a healthy state rather than sticking for ever: a card
                // that still shows yesterday's unplugged cable next to a working printer is how
                // an operator learns to ignore it.
                d.last_error = error.or(if matches!(link, DeviceLink::Idle | DeviceLink::Printing) {
                    None
                } else {
                    d.last_error.clone()
                });
            }
        }
    }

    fn mark_command_done(&self, device_id: &str) {
        if let Ok(mut devices) = self.devices.lock() {
            if let Some(d) = devices.iter_mut().find(|d| d.device.id == device_id) {
                d.last_command = Some(Instant::now());
            }
        }
    }

    /// Forget every device — the assignment changed, or the shell is shutting down.
    pub fn clear(&self) {
        if let Ok(mut devices) = self.devices.lock() {
            devices.clear();
        }
    }
}

/// Things worth telling the shell about.
pub enum Event {
    /// The bridge is up for a device and the hub accepted it.
    Registered(String),
    /// Refused for a reason retrying will not fix (unassigned, revoked, taken over).
    Refused { device_id: String, code: String },
    /// The link ended, or could not be made, and is tried again.
    ///
    /// ⚠ **Carries WHY** (lgr#811). It was a bare id, and one log line served a reset, a TLS error,
    /// a port that would not open, a failed ping and a hub that closed the socket. When a soak lane
    /// saved a sale without its receipt, the till's line for that second named no error, and the
    /// cause could only be matched to it by its signature.
    Disconnected { device_id: String, why: String },
    /// The hub said nothing for `SILENT_AFTER`, pings unanswered: given up, and connecting again.
    Silent(String),
}

/// Fetch what this desktop may bridge.
///
/// ⚠ Re-fetched on every reconnect rather than cached at enrollment: an admin moving a printer
/// from COM3 to COM4, or assigning a device to a different till, has to reach the running shell.
pub fn fetch_assignment(server_url: &str) -> Result<Vec<AssignedDevice>, String> {
    let token = enroll::mint_token(server_url).map_err(|e| e.to_string())?;
    let url = format!("{}/api/desktop/v1/fiscal-devices", server_url.trim_end_matches('/'));
    let client = crate::trust::client_for(server_url, Duration::from_secs(15))?;

    let res = crate::trust::desktop_headers(client.get(&url), server_url, &token)
        .send()
        .map_err(|_| "server_unreachable".to_string())?;
    if !res.status().is_success() {
        return Err(format!("assignment_refused_{}", res.status().as_u16()));
    }

    #[derive(serde::Deserialize)]
    struct Body {
        #[serde(rename = "fiscalDevices")]
        fiscal_devices: Vec<AssignedDevice>,
    }
    let body: Body = res.json().map_err(|e| e.to_string())?;
    Ok(body.fiscal_devices)
}

/// The device assignment, asked until the server gives it (lgr#575).
///
/// ⚠ **Asked once, it left a till with no fiscal device for the life of the process.** A till whose
/// LGR Desktop started while its server was away (the shop's PC up before the master, the master
/// down for its night update, the tills back first after a power cut) logged "could not read the
/// device assignment" and opened nothing. Its window and presence came back with the server, its
/// printer never did, until somebody restarted the app. A bridge that registered once reconnects
/// on its own (`run`); one that never read its assignment had nothing to reconnect.
///
/// Asked again with presence's backoff (1 s, doubling, 60 s at most) until it answers, a failure
/// no retry can change ([`assignment_given_up`]), `stop` or [`halt`]. Nothing is open while it
/// asks, so this can never put a second thread on a serial port.
///
/// #767: a wait ends early on a ring of `wake` (**Retry now**, or the window or presence finding the
/// server), and the answer rings it, so the window and presence do not sit out their own backoff.
/// The shop lanes had presence 25 to 55 s behind a bridge that had registered.
pub fn fetch_assignment_until(
    server_url: &str,
    stop: &AtomicBool,
    wake: &Wake,
    on_retry: impl FnMut(&str, u64),
) -> Result<Vec<AssignedDevice>, String> {
    assignment_until_woken(
        || fetch_assignment(server_url),
        wake,
        || stop.load(Ordering::SeqCst) || halted(),
        on_retry,
    )
}

/// [`assignment_until`] on the real clock, waiting on `wake` (`wake.rs` says which rings count: one
/// after the try began), and ringing it once the server answers.
fn assignment_until_woken(
    mut fetch: impl FnMut() -> Result<Vec<AssignedDevice>, String>,
    wake: &Wake,
    stopped: impl Fn() -> bool,
    on_retry: impl FnMut(&str, u64),
) -> Result<Vec<AssignedDevice>, String> {
    let seen = Cell::new(wake.current());
    let out = assignment_until(
        || {
            seen.set(wake.current());
            fetch()
        },
        |secs| wake.sleep(secs, seen.get(), &stopped) != Woke::Stopped,
        on_retry,
    );
    if out.is_ok() {
        // The server answered, whatever it assigned: the window and presence try now too.
        wake.ring();
    }
    out
}

/// [`fetch_assignment_until`] with its network and its clock passed in: pure, and tested as such.
/// `wait(secs)` sleeps that long and says whether to go on.
fn assignment_until(
    mut fetch: impl FnMut() -> Result<Vec<AssignedDevice>, String>,
    mut wait: impl FnMut(u64) -> bool,
    mut on_retry: impl FnMut(&str, u64),
) -> Result<Vec<AssignedDevice>, String> {
    let mut attempt = 0u32;
    loop {
        let err = match fetch() {
            Ok(devices) => return Ok(devices),
            Err(e) => e,
        };
        if assignment_given_up(&err) {
            return Err(err);
        }
        let secs = presence::backoff_secs(attempt);
        on_retry(&err, secs);
        if !wait(secs) {
            return Err(format!("{err} (stopped before asking again)"));
        }
        attempt = attempt.saturating_add(1);
    }
}

/// Is a failure to read the assignment final? Only what no retry can change: a credential
/// [`classify_mint_error`] calls final (revoked, outdated, nothing to sign with), and a server that
/// says this desktop may not ask (`403`) or knows no such route (`404`, `410`). Everything else, the
/// server being away above all, is asked again: the ingress of a master whose API is coming back
/// answers `502`, which a till that gave up on would hold against it until restarted.
fn assignment_given_up(err: &str) -> bool {
    match err.strip_prefix("assignment_refused_").and_then(|s| s.parse::<u16>().ok()) {
        Some(403 | 404 | 410) => true,
        Some(_) => false,
        None => matches!(classify_mint_error(err), Outcome::Fatal(_)),
    }
}

/// The websocket URL for the bridge, derived from the server's own scheme.
///
/// ⚠ Never carries a credential. The register MESSAGE does — a token in a URL lands in ingress and
/// proxy logs, which is S-05's lesson and the same rule `presence.rs` follows.
pub fn ws_url(server_url: &str) -> Option<String> {
    let base = server_url.trim_end_matches('/');
    let (scheme, rest) = base
        .strip_prefix("https://")
        .map(|r| ("wss://", r))
        .or_else(|| base.strip_prefix("http://").map(|r| ("ws://", r)))?;
    Some(format!("{}{}/ws/fiscal-bridge", scheme, rest))
}

/// How the hub's answers map to what the bridge does about them. Pure, so the mapping is tested
/// without a socket.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Registered,
    /// Refused; the `String` is the machine-readable code.
    Error(String),
    Evicted,
    Command { id: String, frame: String, isl: bool, timeout_ms: Option<u64> },
    Info,
    Pong,
}

pub fn classify(text: &str) -> Option<Incoming> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    match v.get("type")?.as_str()? {
        "fiscal:bridge:registered" => Some(Incoming::Registered),
        "fiscal:bridge:error" => Some(Incoming::Error(
            v.get("code").and_then(|c| c.as_str()).unwrap_or("error").to_string(),
        )),
        "fiscal:bridge:evicted" => Some(Incoming::Evicted),
        "fiscal:bridge:info" => Some(Incoming::Info),
        "pong" => Some(Incoming::Pong),
        "fiscal:command" => Some(Incoming::Command {
            id: v.get("commandId")?.as_str()?.to_string(),
            frame: v.get("frame")?.as_str()?.to_string(),
            isl: v.get("protocol").and_then(|p| p.as_str()) == Some("isl"),
            timeout_ms: v.get("timeoutMs").and_then(|t| t.as_u64()),
        }),
        _ => None,
    }
}

/// Is this refusal worth retrying?
///
/// ⚠ `bridge_in_use` IS retried, with backoff: the other holder may be a tab that is about to be
/// closed, and a till that gave up for good would need a restart to come back. The rest are
/// states only an admin can change, so hammering them only loads the hub (a refusal is not audited).
pub fn is_fatal(code: &str) -> bool {
    matches!(
        code,
        "device_not_assigned"
            | "device_not_found"
            | "desktop_revoked"
            | "key_rotated"
            | "unauthenticated"
            | "forbidden"
            | "org_mismatch"
            | "bridged_by_desktop"
    )
}

/// Run one device's bridge until `stop` is set. Intended for a dedicated thread.
///
/// #767: its wait ends early on a ring of `wake`, and a registration rings it (presence's
/// `run` does the same on `desktop:authenticated`).
pub fn run(
    server_url: String,
    device: AssignedDevice,
    state: Arc<BridgeState>,
    wake: Arc<Wake>,
    stop: Arc<AtomicBool>,
    mut on_event: impl FnMut(Event),
) {
    state.register_device(device.clone());

    let Some(port_name) = device.port.clone() else {
        // Nothing to open. Said once and left alone: an admin has to set the port, and a retry
        // loop against a missing setting is a log full of nothing.
        state.set_link(&device.id, DeviceLink::NoPort, Some("no serial port configured".into()));
        return;
    };

    let mut attempt = 0u32;
    while !stop.load(Ordering::SeqCst) && !halted() {
        // A ring must come after this to cut the wait below short (`wake.rs`).
        let mut seen = wake.current();
        // Whether this session got as far as the hub's `registered`, seen in front of the caller's
        // handler: a link that worked starts the backoff over (`next_attempt`).
        let mut registered = false;
        let outcome = connect_once(&server_url, &device, &port_name, &state, &stop, &mut |event| {
            if matches!(event, Event::Registered(_)) {
                registered = true;
                // The hub is back: the window's probe and presence try now too.
                wake.ring();
            }
            on_event(event)
        });
        if registered {
            // ⚠ What rang while this session worked is stale once it ends (`wake.rs`).
            seen = wake.current();
        }
        attempt = next_attempt(attempt, &outcome, registered);
        match outcome {
            Outcome::Fatal(code) => {
                on_event(Event::Refused { device_id: device.id.clone(), code });
                return;
            }
            // Told to stop: nothing ended by itself, and nothing is tried again.
            _ if stop.load(Ordering::SeqCst) || halted() => break,
            Outcome::Closed(why) | Outcome::Unreachable(why) => {
                on_event(Event::Disconnected { device_id: device.id.clone(), why })
            }
            Outcome::Silent => on_event(Event::Silent(device.id.clone())),
        }

        wake.sleep(presence::backoff_secs(attempt), seen, || stop.load(Ordering::SeqCst) || halted());
    }
    state.set_link(&device.id, DeviceLink::Offline, None);
}

/// How one connection ended. `Closed` and `Unreachable` say what happened, for the log.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// The hub closed the socket, or this side was told to stop.
    Closed(String),
    /// The hub said nothing for `SILENT_AFTER` (#591).
    Silent,
    /// The link could not be made, or it broke.
    Unreachable(String),
    Fatal(String),
}

/// The backoff step after a connection ended, from the step before it.
///
/// ⚠ **A session that registered starts the count over, whatever ended it** (lgr#811), as presence
/// does since #741. The count used to go back to 0 only on a close frame and on silence, and a hub
/// that stops or restarts reaches a till as a read error. A bridge that had worked for hours kept
/// the step the outage before it had left, so the wait before its FIRST retry grew with every
/// outage the app had seen, up to a minute, and a till prints nothing for as long as that wait
/// lasts. The soak's lost link came back after 4 s, not 2: one failed try during the master's
/// update, 36 minutes earlier, was still being counted.
///
/// ⚠ Pure and tested, like `presence::next_attempt`.
fn next_attempt(attempt: u32, outcome: &Outcome, registered: bool) -> u32 {
    let attempt = if registered { 0 } else { attempt };
    match outcome {
        // A close frame: asked to go, so back at once. And a link that went silent was up a minute
        // ago: the hub may well be back already.
        Outcome::Closed(_) | Outcome::Silent => 0,
        Outcome::Unreachable(_) => attempt.saturating_add(1),
        // `run` ends on this one.
        Outcome::Fatal(_) => attempt,
    }
}

/// What a failure to mint the bridge's credential means, from `enroll`'s error code. Pure, and
/// tested as such, as `presence::classify_mint_error` is.
///
/// ⚠ **Only a refusal no retry can change stops the bridge**: the desktop was revoked, its build
/// is below the server's minimum (FR-14.29; it mints again once it has updated), a code
/// [`is_fatal`] already names, or a local failure (no key, no secure storage). Everything else is
/// tried again with the backoff, `token_failed` above all. A master that is restarting answers
/// from its ingress while its API comes back, `502` with a text body, and that reads as
/// `token_failed`, having no code. Taken as final, it left the till holding no fiscal device until
/// LGR Desktop was restarted (lgr#567): after an update, a night restart or a power cut.
///
/// ⚠ `not_registered` stays final, and it now means it: the record is written whole
/// (`keystore::write_atomically`), and `enroll::registered` looks twice before saying so. Until
/// lgr#587 a read could catch the record half-written by presence's mint at the same start, and
/// the bridge gave its device up on a machine that was registered all along.
fn classify_mint_error(code: &str) -> Outcome {
    match code {
        "desktop_revoked" | "desktop_outdated" => Outcome::Fatal(code.to_string()),
        "not_registered" | "no_secure_storage" | "no_key" | "bad_key" | "client_build_failed" => {
            Outcome::Fatal(code.to_string())
        }
        _ if is_fatal(code) => Outcome::Fatal(code.to_string()),
        _ => Outcome::Unreachable(format!("no credential ({code})")),
    }
}

fn connect_once(
    server_url: &str,
    device: &AssignedDevice,
    port_name: &str,
    state: &Arc<BridgeState>,
    stop: &Arc<AtomicBool>,
    on_event: &mut impl FnMut(Event),
) -> Outcome {
    state.set_link(&device.id, DeviceLink::Opening, None);

    // ── The credential first ──────────────────────────────────────────────────────────────────
    // Minting before opening anything tells us which of "unreachable" and "refused" this is, and
    // means a revoked till never touches the serial port at all.
    let token = match enroll::mint_token(server_url) {
        Ok(t) => t,
        Err(e) => {
            let msg = e.to_string();
            let outcome = classify_mint_error(&msg);
            let link = if matches!(outcome, Outcome::Fatal(_)) { DeviceLink::Error } else { DeviceLink::Offline };
            state.set_link(&device.id, link, Some(msg));
            return outcome;
        }
    };

    // ── The serial port ───────────────────────────────────────────────────────────────────────
    // ⚠ Opened BEFORE registering. Registering first would have the hub believe the device is
    // online and route a sale to a port we then fail to open — the sale would wait out the full
    // 60 s bridge timeout and the cashier would be told nothing useful.
    let mut serial = match serialport::new(port_name, device.baud_rate)
        .timeout(SERIAL_READ_SLICE)
        .open()
    {
        Ok(p) => p,
        Err(e) => {
            // The other owner is usually a Chrome tab (Web Serial takes the port exclusively), or
            // the device is switched off. Both are worth retrying — the tab may be closed.
            let msg = format!("cannot open {port_name}: {e}");
            state.set_link(&device.id, DeviceLink::InUse, Some(msg.clone()));
            return Outcome::Unreachable(msg);
        }
    };

    let Some(url) = ws_url(server_url) else {
        return Outcome::Fatal("invalid_server_url".into());
    };
    // Pinned and straight to a master, with its credential on the upgrade (FR-20.31, FR-20.32): the
    // fiscal path stays on the shop's LAN (FR-20.36).
    //
    // ⚠ Read through `HubSocket` and never with a receive timeout (lgr#811): on Windows a receive
    // that times out as a command arrives loses the command, and the sale goes without its receipt.
    let mut socket = match crate::trust::ws_connect(&url, &token).and_then(|s| HubSocket::new(s).map_err(|e| e.to_string())) {
        Ok(socket) => socket,
        Err(e) => {
            state.set_link(&device.id, DeviceLink::Offline, Some("hub unreachable".into()));
            return Outcome::Unreachable(format!("the hub could not be reached: {e}"));
        }
    };

    // ⚠ FIRST message, within the hub's 10 s deadline, and never in the URL.
    let register = serde_json::json!({
        "type": "fiscal:bridge:register",
        "deviceNumber": device.device_number,
        "token": token,
    });
    if let Err(e) = socket.send(Message::Text(register.to_string())) {
        return Outcome::Unreachable(format!("the registration could not be sent: {e}"));
    }

    let mut last_heard = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        // ⚠ `halted()` as well as `stop`: revocation may be discovered by a different thread
        // entirely (`mark_revoked`, from inside `mint_token`), and this port has to be let go of
        // whichever path noticed.
        if stop.load(Ordering::SeqCst) || halted() {
            socket.close();
            return Outcome::Closed("told to stop".into());
        }

        // #591: ask a quiet hub, and give a silent one up rather than read it for ever.
        match next(last_heard.elapsed(), last_ping.elapsed()) {
            Next::Dead => {
                state.set_link(&device.id, DeviceLink::Offline, Some("the hub stopped answering".into()));
                return Outcome::Silent;
            }
            Next::Ping => {
                if let Err(e) = socket.send(Message::Text(PING.to_string())) {
                    state.set_link(&device.id, DeviceLink::Offline, None);
                    return Outcome::Unreachable(format!("the ping could not be sent: {e}"));
                }
                last_ping = Instant::now();
            }
            Next::Listen => {}
        }

        let text = match socket.read(WS_READ_SLICE) {
            Ok(Some(message)) => {
                // Anything at all is the hub alive: its `pong`, a command, a control frame.
                last_heard = Instant::now();
                match message {
                    Message::Text(t) => t,
                    Message::Close(frame) => {
                        return Outcome::Closed(format!("the hub closed the socket{}", crate::socket::close_note(&frame)))
                    }
                    _ => continue,
                }
            }
            // Nothing yet: back to `stop` and the clock.
            Ok(None) => continue,
            Err(e) => {
                state.set_link(&device.id, DeviceLink::Offline, None);
                return Outcome::Unreachable(e);
            }
        };

        match classify(&text) {
            Some(Incoming::Registered) => {
                state.set_link(&device.id, DeviceLink::Idle, None);
                on_event(Event::Registered(device.id.clone()));
            }
            Some(Incoming::Error(code)) => {
                let fatal = is_fatal(&code);
                // ⚠ Three distinct states, because an operator reads them and they mean different
                // things to do: `in_use` = close the other tab; `unassigned` = an admin must
                // assign the device; `error` = something else, look in the log.
                let link = match code.as_str() {
                    "bridge_in_use" => DeviceLink::InUse,
                    "device_not_assigned" | "device_not_found" | "bridged_by_desktop" => {
                        DeviceLink::Unassigned
                    }
                    _ => DeviceLink::Error,
                };
                state.set_link(&device.id, link, Some(code.clone()));
                socket.close();
                return if fatal {
                    Outcome::Fatal(code)
                } else {
                    Outcome::Unreachable(format!("the hub refused the registration ({code})"))
                };
            }
            Some(Incoming::Evicted) => {
                // An admin took the device, or this desktop was revoked. Either way the port is
                // not ours any more — let go of it rather than holding it against the new owner.
                state.set_link(&device.id, DeviceLink::InUse, Some("taken over".into()));
                socket.close();
                return Outcome::Fatal("evicted".into());
            }
            Some(Incoming::Command { id, frame, isl, timeout_ms }) => {
                if let Err(e) = relay(&mut socket, &mut *serial, state, device, &id, &frame, isl, timeout_ms) {
                    // The device has done what it was told, and the hub will not hear of it on this
                    // socket: it learns of the close, and the next connection starts clean.
                    state.set_link(&device.id, DeviceLink::Offline, None);
                    return Outcome::Unreachable(format!("the answer to a command could not be sent: {e}"));
                }
                // The exchange held the loop for as long as the device took (a Z report runs for
                // minutes): the hub was waiting on it, not silent.
                last_heard = Instant::now();
            }
            Some(Incoming::Info) | Some(Incoming::Pong) | None => {}
        }
    }
}

/// Relay one command: decode → write to the port → collect the answer → answer the hub.
///
/// ⚠ Synchronous, inside the read loop, which is what serializes commands on the port. Two frames
/// sharing a serial line is the one thing the protocol cannot survive.
///
/// An `Err` is the answer failing to leave, never the command failing: a device that did not
/// answer is still answered for (`fiscal:response:error`).
#[allow(clippy::too_many_arguments)]
fn relay(
    socket: &mut HubSocket,
    serial: &mut dyn serialport::SerialPort,
    state: &Arc<BridgeState>,
    device: &AssignedDevice,
    command_id: &str,
    frame_b64: &str,
    isl: bool,
    timeout_ms: Option<u64>,
) -> Result<(), String> {
    let engine = base64::engine::general_purpose::STANDARD;
    let Ok(frame) = engine.decode(frame_b64) else {
        return answer_error(socket, command_id, "the hub sent a frame that is not base64");
    };
    if frame.is_empty() {
        return answer_error(socket, command_id, "the hub sent an empty frame");
    }

    state.inflight.fetch_add(1, Ordering::SeqCst);
    state.set_link(&device.id, DeviceLink::Printing, None);

    let result = exchange(serial, &frame, isl, timeout_ms);

    state.inflight.fetch_sub(1, Ordering::SeqCst);
    // ⚠ Recorded even on failure: C13 must not install an update over a till that is being used
    // but failing, and "the last command was 10 seconds ago" is true either way.
    state.mark_command_done(&device.id);

    match result {
        Ok(bytes) => {
            state.set_link(&device.id, DeviceLink::Idle, None);
            socket.send(Message::Text(
                serde_json::json!({
                    "type": "fiscal:response",
                    "commandId": command_id,
                    "frame": engine.encode(&bytes),
                })
                .to_string(),
            ))
        }
        Err(e) => {
            // ⚠ An ANSWER, never a dropped command. Saying nothing makes the hub wait out its
            // full 60 s timeout, and the POS then reports a timeout instead of the real cause —
            // and a print failure must surface as `receiptError` with the sale still saved
            // (CLAUDE.md), which it cannot do if it never learns what went wrong.
            //
            // ⚠ And NOT a device `error` status: an `error` device makes the hub 503 every sale
            // once no bridge holds it. This is a per-command failure, reported as one.
            state.set_link(&device.id, DeviceLink::Idle, Some(e.clone()));
            answer_error(socket, command_id, &e)
        }
    }
}

fn answer_error(socket: &mut HubSocket, command_id: &str, error: &str) -> Result<(), String> {
    socket.send(Message::Text(
        serde_json::json!({
            "type": "fiscal:response:error",
            "commandId": command_id,
            "error": error,
        })
        .to_string(),
    ))
}

/// Write the frame and collect the device's answer, with the browser relay's read budgets.
fn exchange(
    serial: &mut dyn serialport::SerialPort,
    frame: &[u8],
    isl: bool,
    timeout_ms: Option<u64>,
) -> Result<Vec<u8>, String> {
    serial.write_all(frame).map_err(|e| format!("serial write failed: {e}"))?;
    serial.flush().map_err(|e| format!("serial flush failed: {e}"))?;

    if isl {
        read_isl(serial, frame, timeout_ms)
    } else {
        read_heuristic(serial)
    }
}

fn read_isl(
    serial: &mut dyn serialport::SerialPort,
    frame: &[u8],
    timeout_ms: Option<u64>,
) -> Result<Vec<u8>, String> {
    let budget = timeout_ms.filter(|t| *t > 0).unwrap_or(ISL_DEFAULT_BUDGET_MS);
    let long = budget > ISL_LONG_COMMAND_MS;
    let deadline = Instant::now() + Duration::from_millis(budget);

    // ⚠ `frame[2]` is the SEQ. The collector stops at the frame carrying THIS SEQ, so a late
    // answer to an earlier command cannot be handed back as this one's.
    let seq = *frame.get(2).ok_or("the hub sent a frame too short to carry a SEQ")?;
    let mut collector = IslCollector::new(seq);

    // Until the first byte arrives a silent line is given ISL_FIRST_BYTE_MS, not the whole
    // budget: a device that is switched off is then reported in 2.5 s instead of 30.
    let mut quiet_limit = if long { budget } else { ISL_FIRST_BYTE_MS };
    let mut last_byte = Instant::now();
    let mut buf = [0u8; 512];

    loop {
        if Instant::now() >= deadline {
            return Err(timeout_message(collector.received, budget));
        }
        if last_byte.elapsed() >= Duration::from_millis(quiet_limit) {
            return Err(timeout_message(collector.received, quiet_limit));
        }

        match serial.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => {
                last_byte = Instant::now();
                // SYN (busy, every 60 ms) extends the wait, so a long print is not cut off.
                quiet_limit = if long { budget } else { ISL_IDLE_MS };
                match collector.push(&buf[..n]) {
                    Collect::More => {}
                    Collect::Frame | Collect::Nak => return Ok(collector.bytes()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(format!("serial read failed: {e}")),
        }
    }
}

fn timeout_message(received: usize, ms: u64) -> String {
    if received > 0 {
        // ⚠ Worth distinguishing: bytes arriving but no complete frame is a protocol or cabling
        // problem, while total silence is almost always a switched-off device or the wrong port.
        format!("the device answered {received} bytes but no complete frame within {ms} ms")
    } else {
        format!("the device did not answer within {ms} ms")
    }
}

fn read_heuristic(serial: &mut dyn serialport::SerialPort) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + Duration::from_millis(HEURISTIC_BUDGET_MS);
    let mut collector = HeuristicCollector::new();
    let mut buf = [0u8; 512];
    let mut received = 0usize;

    loop {
        if Instant::now() >= deadline {
            return Err(timeout_message(received, HEURISTIC_BUDGET_MS));
        }
        match serial.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => {
                received += n;
                match collector.push(&buf[..n]) {
                    Collect::More => {}
                    Collect::Frame | Collect::Nak => return Ok(collector.bytes()),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(format!("serial read failed: {e}")),
        }
    }
}

/// The serial ports this machine can see, for `report_self` (FR-14.21).
///
/// ⚠ Names only. An admin picking "COM4" from a list on the Desktops page is the whole point, and
/// a till that reports nothing leaves them typing a port name from memory.
pub fn visible_ports() -> Vec<String> {
    serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_url_follows_the_scheme_of_the_server() {
        assert_eq!(ws_url("https://lgrai.app").unwrap(), "wss://lgrai.app/ws/fiscal-bridge");
        assert_eq!(ws_url("https://lgrai.app/").unwrap(), "wss://lgrai.app/ws/fiscal-bridge");
        // A dev hub on loopback is plain http and must not be upgraded to wss.
        assert_eq!(
            ws_url("http://127.0.0.1:4001").unwrap(),
            "ws://127.0.0.1:4001/ws/fiscal-bridge"
        );
        assert!(ws_url("ftp://x").is_none());
        assert!(ws_url("lgrai.app").is_none());
    }

    #[test]
    fn the_credential_is_never_in_the_socket_url() {
        // ⚠ Structural, same rule as the presence socket: a token in a URL lands in proxy logs.
        let url = ws_url("https://lgrai.app").unwrap();
        for forbidden in ["token", "?", "assertion", "desktopId", "deviceNumber"] {
            assert!(!url.contains(forbidden), "{forbidden} must not appear in {url}");
        }
    }

    #[test]
    fn hub_messages_map_to_what_the_bridge_does_about_them() {
        assert_eq!(
            classify(r#"{"type":"fiscal:bridge:registered","deviceNumber":"12345678"}"#),
            Some(Incoming::Registered)
        );
        assert_eq!(
            classify(r#"{"type":"fiscal:bridge:error","code":"bridge_in_use"}"#),
            Some(Incoming::Error("bridge_in_use".into()))
        );
        assert_eq!(classify(r#"{"type":"fiscal:bridge:evicted"}"#), Some(Incoming::Evicted));
        assert_eq!(classify(r#"{"type":"pong","timestamp":1}"#), Some(Incoming::Pong));
    }

    #[test]
    fn an_error_without_a_code_still_refuses() {
        // The hub sends a bare `message` for a few shape failures ("deviceNumber required").
        assert_eq!(
            classify(r#"{"type":"fiscal:bridge:error","message":"deviceNumber required"}"#),
            Some(Incoming::Error("error".into()))
        );
    }

    #[test]
    fn a_command_carries_its_id_frame_and_framing() {
        let msg = r#"{"type":"fiscal:command","commandId":"c1","frame":"AQID","protocol":"isl","timeoutMs":9000}"#;
        assert_eq!(
            classify(msg),
            Some(Incoming::Command {
                id: "c1".into(),
                frame: "AQID".into(),
                isl: true,
                timeout_ms: Some(9000)
            })
        );
    }

    #[test]
    fn a_command_without_a_protocol_takes_the_heuristic_path() {
        // ⚠ Datecs and Tremol send no `protocol` field. Defaulting to ISL would hang every
        // non-Eltrade device, because an ISL collector never sees a frame it recognises.
        let msg = r#"{"type":"fiscal:command","commandId":"c2","frame":"AQID"}"#;
        match classify(msg) {
            Some(Incoming::Command { isl, timeout_ms, .. }) => {
                assert!(!isl);
                assert_eq!(timeout_ms, None);
            }
            other => panic!("expected a command, got {other:?}"),
        }
    }

    #[test]
    fn a_command_missing_its_id_or_frame_is_not_a_command() {
        // Rubbish is ignored rather than relayed as an empty write to the printer.
        assert_eq!(classify(r#"{"type":"fiscal:command","frame":"AQID"}"#), None);
        assert_eq!(classify(r#"{"type":"fiscal:command","commandId":"c1"}"#), None);
    }

    #[test]
    fn rubbish_is_ignored_rather_than_crashing_the_bridge() {
        assert!(classify("not json").is_none());
        assert!(classify("{}").is_none());
        assert!(classify(r#"{"type":"something:else"}"#).is_none());
        assert!(classify(r#"{"type":123}"#).is_none());
    }

    #[test]
    fn a_quiet_hub_is_asked_and_a_silent_one_given_up() {
        // lgr#591: the soak's master was updated, its connections died without a close, and this
        // bridge read nothing for the trial's last hour while presence, which has a deadline, was
        // back in seconds.
        let s = Duration::from_secs;
        assert_eq!(next(s(0), s(0)), Next::Listen);
        assert_eq!(next(s(19), s(19)), Next::Listen, "quiet, not for long");
        assert_eq!(next(s(20), s(20)), Next::Ping);
        assert_eq!(next(s(25), s(5)), Next::Listen, "asked 5 s ago: waiting for its pong");
        assert_eq!(next(s(40), s(20)), Next::Ping, "asked again while it stays quiet");
        assert_eq!(next(s(59), s(19)), Next::Listen);
        assert_eq!(next(s(60), s(0)), Next::Dead, "a ping into a silent link tells nothing");
        assert_eq!(next(s(3_600), s(3_600)), Next::Dead);
    }

    #[test]
    fn one_lost_pong_never_ends_the_link() {
        assert!(SILENT_AFTER >= PING_AFTER * 3, "two pings go unanswered before the link is given up");
        assert!(SILENT_AFTER < crate::presence::SILENT_AFTER, "the fiscal path notices no later than presence");
    }

    #[test]
    fn the_ping_is_what_the_hub_answers_with_pong() {
        // fiscal-bridge.ts: `case 'ping': ws.send({ type: 'pong', … })`, and a pong reads as the hub alive.
        let v: serde_json::Value = serde_json::from_str(PING).unwrap();
        assert_eq!(v["type"], "ping");
        assert_eq!(classify(r#"{"type":"pong","timestamp":1}"#), Some(Incoming::Pong));
    }

    #[test]
    fn bridge_in_use_is_retried_but_an_assignment_refusal_is_not() {
        // ⚠ The distinction that decides whether a till comes back by itself. The other holder of
        // a port is usually a tab somebody will close; an unassigned device needs an admin.
        assert!(!is_fatal("bridge_in_use"));
        assert!(is_fatal("device_not_assigned"));
        assert!(is_fatal("desktop_revoked"));
        assert!(is_fatal("key_rotated"));
        assert!(is_fatal("bridged_by_desktop"));
        // An unknown code is retried: a newer hub may refuse for a reason this build predates,
        // and giving up for good on something we do not understand needs a restart to undo.
        assert!(!is_fatal("something_new"));
    }

    /// `assignment_until` against a server that fails `failures` first (each `Err` in turn), then
    /// gives one device: what it returned, the waits it asked for, and how often it fetched.
    fn ask(failures: &[&str], go_on: bool) -> (Result<Vec<AssignedDevice>, String>, Vec<u64>, usize) {
        let mut answers: Vec<Result<Vec<AssignedDevice>, String>> = failures.iter().map(|e| Err(e.to_string())).collect();
        answers.push(Ok(vec![dev()]));
        answers.reverse();
        let mut fetched = 0;
        let mut waits = Vec::new();
        let mut retried = Vec::new();
        let out = assignment_until(
            || {
                fetched += 1;
                answers.pop().expect("asked after the server answered")
            },
            |secs| {
                waits.push(secs);
                go_on
            },
            |err, secs| retried.push((err.to_string(), secs)),
        );
        assert_eq!(retried.len(), waits.len(), "every retry is said before its wait");
        (out, waits, fetched)
    }

    #[test]
    fn a_till_started_while_its_server_was_away_asks_until_it_answers() {
        // lgr#575: one `server_unreachable` at start used to leave the till with no fiscal device
        // until LGR Desktop was restarted. The shop lane `shop-ubuntu-nomcast` found it.
        let (out, waits, fetched) = ask(&["server_unreachable", "server_unreachable", "server_unreachable"], true);
        assert_eq!(out.expect("the server answered in the end").len(), 1);
        assert_eq!(waits, vec![1, 2, 4], "presence's backoff");
        assert_eq!(fetched, 4);
    }

    #[test]
    fn a_master_coming_back_is_asked_again_whatever_it_says_meanwhile() {
        // Its ingress answers 502 while the API starts, a mint fails `token_failed` on that text,
        // and a body that is not the assignment is no reason to give up either.
        let (out, waits, _) = ask(
            &[
                "assignment_refused_502",
                "token_failed",
                "assignment_refused_503",
                "assignment_refused_401",
                "error decoding response body",
                "server_timeout",
            ],
            true,
        );
        assert!(out.is_ok());
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 32]);
    }

    #[test]
    fn the_backoff_stops_growing_at_a_minute() {
        let (out, waits, _) = ask(&["server_unreachable"; 9], true);
        assert!(out.is_ok());
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn only_what_no_retry_can_change_stops_the_asking() {
        for code in [
            "desktop_revoked",
            "desktop_outdated",
            "not_registered",
            "no_key",
            "client_build_failed",
            "assignment_refused_403",
            "assignment_refused_404",
        ] {
            let (out, waits, fetched) = ask(&[code], true);
            assert_eq!(out.expect_err("final"), code, "{code} is said as it was");
            assert!(waits.is_empty(), "{code} must not be asked again");
            assert_eq!(fetched, 1);
        }
    }

    #[test]
    fn a_stop_ends_the_asking() {
        // The app quitting, or the till revoked (`halt`), while the server is still away.
        let (out, waits, fetched) = ask(&["server_unreachable", "server_unreachable"], false);
        let err = out.expect_err("stopped");
        assert!(err.starts_with("server_unreachable") && err.contains("stopped"), "{err}");
        assert_eq!((waits, fetched), (vec![1], 1));
    }

    #[test]
    fn the_assignment_answering_wakes_the_window_and_presence() {
        // #767. The shop lanes had the bridge registered while presence still waited out a step of
        // its backoff (32 s, then a minute): presence 25 to 55 s behind it, and the hub not counting
        // the till as present though it printed. The answer rings the loops that wait.
        let wake = Arc::new(Wake::default());
        let waiter = |wake: &Arc<Wake>| {
            let (wake, seen) = (wake.clone(), wake.current());
            std::thread::spawn(move || {
                let started = Instant::now();
                (wake.sleep(60, seen, || false), started.elapsed())
            })
        };
        let (window, presence) = (waiter(&wake), waiter(&wake));
        std::thread::sleep(Duration::from_millis(300));

        let out = assignment_until_woken(|| Ok(vec![dev()]), &wake, || false, |_, _| {});
        assert_eq!(out.expect("answered").len(), 1);
        for (name, handle) in [("window", window), ("presence", presence)] {
            let (woke, took) = handle.join().unwrap();
            assert_eq!(woke, Woke::Rung, "{name}");
            assert!(took < Duration::from_secs(10), "{name} slept {took:?} of its minute");
        }
    }

    #[test]
    fn a_ring_while_the_assignment_was_failing_asks_again_at_once() {
        // The window's probe found the server while this fetch was still failing: the ring came after
        // the fetch began, so the wait after it ends at once instead of a step of the backoff later.
        let wake = Wake::default();
        let mut asked: Vec<Instant> = Vec::new();
        let out = assignment_until_woken(
            || {
                asked.push(Instant::now());
                if asked.len() == 1 {
                    wake.ring(); // another loop, meanwhile
                    Err("server_unreachable".into())
                } else {
                    Ok(vec![dev()])
                }
            },
            &wake,
            || false,
            |_, _| {},
        );
        assert!(out.is_ok());
        assert_eq!(asked.len(), 2);
        let gap = asked[1].duration_since(asked[0]);
        assert!(gap < Duration::from_millis(700), "asked again {gap:?} later; its backoff was 1 s");
    }

    #[test]
    fn a_ring_from_before_the_assignment_was_asked_is_no_reason_to_ask_again() {
        let wake = Wake::default();
        wake.ring();
        let mut asked: Vec<Instant> = Vec::new();
        let out = assignment_until_woken(
            || {
                asked.push(Instant::now());
                if asked.len() == 1 { Err("server_unreachable".into()) } else { Ok(vec![dev()]) }
            },
            &wake,
            || false,
            |_, _| {},
        );
        assert!(out.is_ok());
        let gap = asked[1].duration_since(asked[0]);
        assert!(gap >= Duration::from_millis(900), "asked again {gap:?} later, before its 1 s backoff");
    }

    #[test]
    fn a_master_that_could_not_mint_just_now_is_tried_again() {
        // lgr#567: a restarting master's ingress answers `502` with a text body while its API comes
        // back, which mints as `token_failed`. The bridge took it as final and its till held no
        // fiscal device until LGR Desktop was restarted.
        for code in ["token_failed", "bad_response", "bad_assertion", "server_unreachable", "server_timeout", "something_new"] {
            assert_eq!(
                classify_mint_error(code),
                Outcome::Unreachable(format!("no credential ({code})")),
                "{code} must be tried again, and the log told which it was"
            );
        }
    }

    #[test]
    fn a_bridge_that_registered_starts_the_backoff_over() {
        // lgr#811. The step went back to 0 only on a close frame and on silence, and a hub that
        // stops or restarts reaches a till as a read error. In a 2 h soak a till's link broke 36
        // minutes after its master's update: the one failed try of the update was still counted,
        // and the bridge waited 4 s where 2 would have done. After a few outages it is a minute.
        let broke = || Outcome::Unreachable("the link broke".into());
        let mut attempt = 0;
        for outage in 1..=8 {
            attempt = next_attempt(attempt, &broke(), true);
            assert_eq!(presence::backoff_secs(attempt), 2, "outage {outage}: the first retry after a bridge that worked");
        }
        // Tries that never got as far as the hub's `registered` still back off, to the ceiling: a
        // port another tab holds, a hub that is away, a registration the hub turns down for now.
        let mut attempt = 0;
        let waits: Vec<u64> = (0..7)
            .map(|_| {
                attempt = next_attempt(attempt, &broke(), false);
                presence::backoff_secs(attempt)
            })
            .collect();
        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60]);
        // A close frame and a silent hub start over, as they always did.
        assert_eq!(next_attempt(5, &Outcome::Closed("the hub closed the socket".into()), false), 0);
        assert_eq!(next_attempt(5, &Outcome::Silent, false), 0);
        assert_eq!(next_attempt(5, &Outcome::Silent, true), 0);
    }

    #[test]
    fn a_failed_mint_stops_the_bridge_only_when_no_retry_can_change_it() {
        // Revoked: the key is gone. Outdated: it mints again once it has updated. Local: no key to
        // sign with. And what `is_fatal` names for the hub's own refusals.
        for code in [
            "desktop_revoked",
            "desktop_outdated",
            "not_registered",
            "no_secure_storage",
            "no_key",
            "bad_key",
            "client_build_failed",
            "key_rotated",
            "unauthenticated",
        ] {
            assert_eq!(classify_mint_error(code), Outcome::Fatal(code.to_string()), "{code} must stop the bridge");
        }
    }

    #[test]
    fn an_idle_bridge_is_not_busy_and_the_till_reads_idle() {
        let s = BridgeState::default();
        assert!(!s.is_busy());
        assert_eq!(s.secs_since_last_command(), None);
        assert_eq!(s.till_state(), crate::update::TillState::Idle);
    }

    #[test]
    fn an_in_flight_command_makes_the_till_busy() {
        // ⚠ What C08's Quit waits on: "quit interrupted a receipt" is a bug that only shows up on
        // a customer's till.
        let s = BridgeState::default();
        s.inflight.fetch_add(1, Ordering::SeqCst);
        assert!(s.is_busy());
        assert_eq!(s.till_state(), crate::update::TillState::Busy);

        s.inflight.fetch_sub(1, Ordering::SeqCst);
        assert!(!s.is_busy());
    }

    #[test]
    fn the_exit_wait_returns_at_once_when_nothing_is_in_flight() {
        let s = BridgeState::default();
        let t = Instant::now();
        assert!(s.wait_until_idle(EXIT_WAIT));
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_exit_wait_lets_a_command_in_flight_finish() {
        // lgr#1000: a command that started just before an update's decision finishes before the
        // installer replaces the app.
        let s = Arc::new(BridgeState::default());
        s.inflight.fetch_add(1, Ordering::SeqCst);
        let relay = s.clone();
        let done = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            relay.inflight.fetch_sub(1, Ordering::SeqCst);
        });
        assert!(s.wait_until_idle(EXIT_WAIT));
        assert!(!s.is_busy());
        done.join().unwrap();
    }

    #[test]
    fn the_exit_wait_is_bounded() {
        // ⚠ A stuck bridge must not hold the caller for ever; it is told the command still runs.
        let s = BridgeState::default();
        s.inflight.fetch_add(1, Ordering::SeqCst);
        let t = Instant::now();
        assert!(!s.wait_until_idle(Duration::from_millis(300)));
        assert!(t.elapsed() >= Duration::from_millis(300));
        assert!(s.is_busy());
    }

    #[test]
    fn a_recent_command_keeps_the_till_busy_for_the_window() {
        let s = BridgeState::default();
        s.register_device(dev());
        s.mark_command_done("d1");

        assert!(!s.is_busy(), "nothing is in flight");
        assert_eq!(
            s.till_state(),
            crate::update::TillState::Busy,
            "a command seconds ago still means the till is in use (FR-14.28)"
        );
        assert!(s.secs_since_last_command().unwrap() < 5);
    }

    #[test]
    fn two_devices_both_count_towards_busy() {
        let s = BridgeState::default();
        s.inflight.fetch_add(2, Ordering::SeqCst);
        s.inflight.fetch_sub(1, Ordering::SeqCst);
        assert!(s.is_busy(), "one port idle does not make the till idle");
        s.inflight.fetch_sub(1, Ordering::SeqCst);
        assert!(!s.is_busy());
    }

    #[test]
    fn a_device_with_no_port_is_reported_as_such_rather_than_as_broken() {
        // An admin has not finished configuring it; "error" would send somebody hunting a fault.
        let s = BridgeState::default();
        s.register_device(AssignedDevice { port: None, ..dev() });
        let r = s.report();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].state, "no_port");
        assert_eq!(r[0].last_command_secs_ago, None);
    }

    #[test]
    fn the_report_carries_what_the_overview_renders() {
        let s = BridgeState::default();
        s.register_device(dev());
        s.set_link("d1", DeviceLink::Idle, None);
        let r = s.report();
        assert_eq!(r[0].device_number, "12345678");
        assert_eq!(r[0].name, "Till 2 printer");
        assert_eq!(r[0].port.as_deref(), Some("COM4"));
        assert_eq!(r[0].state, "idle");
        assert_eq!(r[0].last_error, None);
    }

    #[test]
    fn a_healthy_state_clears_a_stale_error() {
        // ⚠ Otherwise the card shows yesterday's unplugged cable next to a working printer, and
        // an operator learns to ignore the field.
        let s = BridgeState::default();
        s.register_device(dev());
        s.set_link("d1", DeviceLink::Error, Some("cannot open COM4".into()));
        assert_eq!(s.report()[0].last_error.as_deref(), Some("cannot open COM4"));

        s.set_link("d1", DeviceLink::Idle, None);
        assert_eq!(s.report()[0].last_error, None);
        assert_eq!(s.report()[0].state, "idle");
    }

    #[test]
    fn an_unhealthy_state_without_a_new_reason_keeps_the_last_one() {
        let s = BridgeState::default();
        s.register_device(dev());
        s.set_link("d1", DeviceLink::Error, Some("cannot open COM4".into()));
        s.set_link("d1", DeviceLink::Offline, None);
        assert_eq!(
            s.report()[0].last_error.as_deref(),
            Some("cannot open COM4"),
            "the reason it went wrong survives into the next unhealthy state",
        );
    }

    #[test]
    fn re_registering_a_device_replaces_it_rather_than_duplicating_it() {
        // The assignment is re-fetched on every reconnect, so this happens routinely.
        let s = BridgeState::default();
        s.register_device(dev());
        s.register_device(AssignedDevice { port: Some("COM7".into()), ..dev() });
        let r = s.report();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].port.as_deref(), Some("COM7"));
    }

    #[test]
    fn clearing_forgets_every_device() {
        let s = BridgeState::default();
        s.register_device(dev());
        s.clear();
        assert!(s.report().is_empty());
        assert_eq!(s.till_state(), crate::update::TillState::Idle);
    }

    #[test]
    fn an_assignment_deserializes_from_what_the_hub_sends() {
        let json = r#"{"id":"d1","deviceNumber":"12345678","name":"T","manufacturer":"eltrade","port":"COM4","baudRate":9600}"#;
        let d: AssignedDevice = serde_json::from_str(json).unwrap();
        assert_eq!(d.device_number, "12345678");
        assert_eq!(d.baud_rate, 9600);
        assert_eq!(d.port.as_deref(), Some("COM4"));
    }

    #[test]
    fn a_missing_baud_rate_falls_back_to_the_usual_one_and_a_null_port_is_none() {
        // The hub sends `port: null` when an admin has not set one — it must not be an error.
        let json = r#"{"id":"d1","deviceNumber":"12345678","port":null}"#;
        let d: AssignedDevice = serde_json::from_str(json).unwrap();
        assert_eq!(d.baud_rate, 115_200);
        assert!(d.port.is_none());
    }

    #[test]
    fn a_timeout_says_whether_the_device_was_silent_or_merely_incomplete() {
        assert!(timeout_message(0, 2500).contains("did not answer"));
        assert!(timeout_message(7, 8000).contains("7 bytes"));
    }

    fn dev() -> AssignedDevice {
        AssignedDevice {
            id: "d1".into(),
            device_number: "12345678".into(),
            name: "Till 2 printer".into(),
            manufacturer: "eltrade".into(),
            port: Some("COM4".into()),
            baud_rate: 115_200,
        }
    }
}
