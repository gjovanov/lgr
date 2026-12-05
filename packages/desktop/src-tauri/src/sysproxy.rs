//! lgr#1014 — the way out for the shell's own calls: straight to the server, or through the proxy
//! the machine is set up with (FR-14.32).
//!
//! FR-14.32 asks a till to work behind a managed network's TLS-inspecting proxy. The trust half
//! always held: native-tls is SChannel on Windows, so a root that a GPO put in the machine store is
//! trusted. This is the proxy half. Before it, the window (WebView2) followed the machine's proxy and
//! the shell's own calls did not. Its sockets dialled straight out (`tungstenite::connect` has no
//! proxy), and its HTTP clients read only the current user's Internet Options. They never read what a
//! GPO sets for the whole machine, nor a PAC script. On a network whose only way out is the proxy, the
//! shell could not enroll, stay present, bridge a fiscal device or check for updates. On one with a
//! direct route as well, those calls went around the inspection the network's policy asks for.
//!
//! **One answer for every call the shell makes** ([`route_for`]):
//! - enrollment and tokens;
//! - presence and the bridge, both their HTTP calls and their sockets (a socket is tunnelled through
//!   the proxy with `CONNECT`, [`tunnel`]);
//! - the update check and the updater's download.
//!
//! **Where the answer comes from:**
//! 1. A loopback name or address is never proxied.
//! 2. The desktop's own *Proxy override* (FR-14.32's setting), when it is set: one HTTP proxy for
//!    everything else. Until lgr#1014 the settings page saved it and nothing read it.
//! 3. When a proxy environment variable is set (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, with
//!    `NO_PROXY`), reqwest's own reading of the environment and the OS decides, as it did before this
//!    module (hyper-util's `Matcher::from_system`). The same reading decides everywhere off Windows:
//!    the environment, and macOS's network settings.
//! 4. Otherwise, on Windows, the settings the window itself follows: Internet Options, read through
//!    WinHTTP as Chromium reads them. They are the user's own, or the machine's when a GPO makes them
//!    per machine (`ProxySettingsPerUser` = 0). Automatic detection (WPAD) and a PAC script are asked
//!    first, then the fixed proxy with its bypass list, in the order Internet Options gives them.
//!
//! ⚠ **A paired master never gets here** (FR-20.31): `trust.rs` reaches it straight, pinned.
//!
//! ⚠ **The override is the shell's, not the window's.** The window keeps following the machine's
//! settings. WebView2 takes a proxy only as a browser argument, fixed for the life of its browser
//! process, so changing it means restarting every window, and that is its own change to make.
//!
//! ⚠ **The floor: never worse than before.** Until lgr#1014 every one of these calls went straight
//! out. Some proxies cannot be used: one that does not answer, one that is not an HTTP proxy, or one
//! that wants a Windows sign-in the shell cannot give (`407`). Such a proxy is passed over for
//! [`HEALTH_TTL`], and the calls go straight out as before. The log says when that starts and when it
//! ends. A proxy that answers and refuses (`403`, `502`) is obeyed: that is the network deciding.
//! - **Why:** the update check follows the same route. A till cut off by a misread PAC or GPO record
//!   could not even be sent the fix.
//! - **What it cannot do:** go around a network that means its proxy to be the only way out. Such a
//!   network blocks the straight route, and the fallback fails as the proxied call did.
//! - **What still proves the proxy path:** lgr-deploy's `proxy-tls` cell. It reads mitmproxy's own
//!   record of the calls, not the shell's.
//!
//! ⚠ **Not followed, on purpose:**
//! - WinHTTP's own proxy (`netsh winhttp`). It is set for services, and the window does not follow it
//!   either. A shell that followed it could disagree with its own window.
//! - SOCKS.
//! - A proxy that asks for Windows-integrated authentication: a `407` is reported as
//!   `proxy_auth_required`.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use hyper_util::client::proxy::matcher::Matcher;

/// How long a reading of the proxy settings is used before they are read again. A VPN that connects
/// or a GPO that refreshes is followed within this time.
const SETTINGS_TTL: Duration = Duration::from_secs(30);

/// A reading of the settings, with when it was made.
type Cached<T> = OnceLock<Mutex<Option<(Instant, T)>>>;

const USER_AGENT: &str = concat!("lgr-desktop/", env!("CARGO_PKG_VERSION"));

/// An HTTP proxy, as the shell talks to one: `CONNECT` for a socket, and an absolute URL for reqwest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    /// A name or an address, an IPv6 one without brackets.
    pub host: String,
    pub port: u16,
    /// A `Proxy-Authorization` value. Only an environment variable's `user:pass@` carries one:
    /// Internet Options never hold a credential.
    pub authorization: Option<String>,
}

impl Proxy {
    /// `http://host:port`, as reqwest and the updater take a proxy.
    pub fn url(&self) -> String {
        format!("http://{}:{}", bracketed(&self.host), self.port)
    }
}

/// The way out for one URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Direct,
    Via(Proxy),
}

/// The route for `url` (`https://`, `wss://`, `http://` or `ws://`).
///
/// Never fails. Whatever cannot be read is a direct route, which is the route every call took before
/// this module.
pub fn route_for(url: &str) -> Route {
    let Some(target) = Target::parse(url) else { return Route::Direct };
    match route_with(&target, override_proxy(), machine_route) {
        // The floor: a proxy that could not be used lately is passed over.
        Route::Via(proxy) if passed_over(&proxy) => Route::Direct,
        route => route,
    }
}

/// [`route_for`], with the proxy it names asked first when nothing recent is known of it. An HTTP
/// client cannot tell a proxy that failed it from a server that did, so the question is asked before
/// one is built: one `CONNECT` per proxy per [`HEALTH_TTL`].
pub fn checked_route(url: &str) -> Route {
    check(route_for(url), url)
}

fn check(route: Route, url: &str) -> Route {
    let Route::Via(proxy) = &route else { return route };
    match known(proxy) {
        Some(None) => return route,
        Some(Some(_)) => return Route::Direct,
        None => {}
    }
    let Some(target) = Target::parse(url) else { return route };
    // Only the proxy's answer is wanted: the tunnel is closed at once.
    let _ = tunnel(proxy, &target.host, target.port, PROBE_TIMEOUT);
    if passed_over(proxy) {
        Route::Direct
    } else {
        route
    }
}

/// The order every route is decided in: loopback is never proxied, the desktop's own *Proxy
/// override* comes next, and the machine's settings decide the rest.
fn route_with(target: &Target, over: Option<Proxy>, machine: impl FnOnce(&Target) -> Route) -> Route {
    if target.is_loopback() {
        return Route::Direct;
    }
    if let Some(proxy) = over {
        return Route::Via(proxy);
    }
    machine(target)
}

fn machine_route(target: &Target) -> Route {
    #[cfg(windows)]
    if !env_configured() {
        return windows::route(target);
    }
    matcher_route(&system_matcher(), target)
}

/// Whether reqwest's own proxy handling still decides for the HTTP clients: off Windows, and wherever
/// a proxy environment variable is set, unless the override is set. [`route_for`] then reads the same
/// settings, so the sockets agree with the HTTP calls.
pub fn reqwest_decides() -> bool {
    override_proxy().is_none() && (!cfg!(windows) || env_configured())
}

// ── The desktop's own setting (FR-14.32's "Proxy override") ─────────────────────────────────

/// What `save_settings` answers when the override is not a proxy address. The settings page
/// translates it.
pub const PROXY_INVALID: &str = "proxy_invalid";

/// The override in force: `settings.proxy`, read at start and again on every save
/// (`settings::save`), so it is always what the settings file says.
static OVERRIDE: RwLock<Option<Proxy>> = RwLock::new(None);

fn override_proxy() -> Option<Proxy> {
    OVERRIDE.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Put the settings' override in force. Empty clears it. Text that is not a proxy address clears it
/// too, and the error says so, for the log: such a value can only be one written before
/// `save_settings` checked it.
pub fn set_override(text: &str) -> Result<(), String> {
    let parsed = parse_override(text);
    *OVERRIDE.write().unwrap_or_else(|p| p.into_inner()) = parsed.clone().ok().flatten();
    parsed.map(|_| ())
}

/// The override as `save_settings` stores it: `http://host:port`, or empty for none.
pub fn normalize_override(text: &str) -> Result<String, String> {
    Ok(parse_override(text)?.map(|p| p.url()).unwrap_or_default())
}

/// `http://host:port` or `host:port` (port 80 when none is given, as Internet Options reads it).
///
/// ⚠ **No credential.** `user:pass@` is refused. The settings file is plain text, it travels in the
/// diagnostics bundle (FR-14.10), and the log's redaction does not look inside a URL. A proxy that
/// asks for a password is given through `HTTPS_PROXY`, which reqwest reads with its credential.
///
/// ⚠ **`https://` is refused** rather than read the way Internet Options would read it (an HTTP
/// proxy). In an environment variable it means TLS to the proxy, which the shell does not speak, and
/// a setting whose meaning depends on where it was learned is a setting that is wrong half the time.
fn parse_override(text: &str) -> Result<Option<Proxy>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let invalid = || PROXY_INVALID.to_string();
    let rest = match text.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
        Some(_) => return Err(invalid()),
        None => text,
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.contains(['@', '/', '?', '#', ' ', ';', ',', '=']) {
        return Err(invalid());
    }
    let proxy = parse_addr(rest).ok_or_else(invalid)?;
    let name_ok = proxy.host.parse::<IpAddr>().is_ok()
        || proxy.host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    if !name_ok {
        return Err(invalid());
    }
    Ok(Some(proxy))
}

// ── The floor: never worse than before ──────────────────────────────────────────────────────

/// How long a proxy that could not be used is passed over, and how long one that answered is trusted
/// before an HTTP client asks it again ([`checked_route`]).
const HEALTH_TTL: Duration = Duration::from_secs(600);

/// How long [`checked_route`] waits for a proxy's answer: what a socket waits.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// What the last `CONNECT` through each proxy showed, and when: `None`, it answered; `Some(why)`, it
/// could not be used.
type Health = HashMap<(String, u16), (Instant, Option<String>)>;

fn health() -> MutexGuard<'static, Health> {
    static HEALTH: OnceLock<Mutex<Health>> = OnceLock::new();
    HEALTH.get_or_init(Mutex::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// What is known of `proxy` within [`HEALTH_TTL`]: `Some(None)`, it answered; `Some(Some(why))`, it
/// could not be used; `None`, nothing recent.
fn known(proxy: &Proxy) -> Option<Option<String>> {
    health()
        .get(&(proxy.host.clone(), proxy.port))
        .filter(|(at, _)| at.elapsed() < HEALTH_TTL)
        .map(|(_, why)| why.clone())
}

/// Whether `proxy` is passed over: its last `CONNECT`, within [`HEALTH_TTL`], could not be used. A
/// call routed through it goes straight out instead.
pub fn passed_over(proxy: &Proxy) -> bool {
    matches!(known(proxy), Some(Some(_)))
}

/// Record what a `CONNECT` through `proxy` showed. The log hears when a proxy starts being passed
/// over (again every [`HEALTH_TTL`] while it lasts) and when it carries calls again, not of each call.
fn note(proxy: &Proxy, unusable: Option<String>) {
    let before = known(proxy);
    health().insert((proxy.host.clone(), proxy.port), (Instant::now(), unusable.clone()));
    match (before, unusable) {
        (Some(Some(_)), Some(_)) => {}
        (_, Some(why)) => log(
            "WARN",
            &format!(
                "system proxy: passing over {} for {} minutes, so the calls go straight out: {why}",
                proxy.url(),
                HEALTH_TTL.as_secs() / 60
            ),
        ),
        (Some(Some(_)), None) => log("INFO", &format!("system proxy: {} carries the calls again", proxy.url())),
        (_, None) => {}
    }
}

type LogFn = Box<dyn Fn(&str, &str) + Send + Sync>;

static LOG: OnceLock<LogFn> = OnceLock::new();

/// Where the floor's lines go, as `(level, line)`: `main.rs` hands in the app's log at start. Until
/// then, and in tests, nowhere.
pub fn set_log(log: impl Fn(&str, &str) + Send + Sync + 'static) {
    let _ = LOG.set(Box::new(log));
}

fn log(level: &str, line: &str) {
    if let Some(log) = LOG.get() {
        log(level, line);
    }
}

/// `builder` taught the machine's proxy. It is left as it is where reqwest's own reading decides
/// ([`reqwest_decides`]). Otherwise every request asks [`route_for`]. `server`'s route is asked once
/// here ([`checked_route`]), so that the requests to it take a cached answer, and a proxy that cannot
/// be used is found before reqwest fails through it.
pub fn reqwest_proxy(builder: reqwest::blocking::ClientBuilder, server: &str) -> reqwest::blocking::ClientBuilder {
    if reqwest_decides() {
        return builder;
    }
    let _ = checked_route(server);
    builder.proxy(reqwest::Proxy::custom(|url| match route_for(url.as_str()) {
        Route::Via(p) => Some(p.url()),
        Route::Direct => None,
    }))
}

/// One line for the log about where the proxy settings come from and what they say. No credential is
/// ever in it: an environment variable's `user:pass@` is not repeated.
pub fn describe() -> String {
    if let Some(proxy) = override_proxy() {
        return format!("this desktop's Proxy override, {}", proxy.url());
    }
    if env_configured() {
        let names: Vec<&str> = PROXY_VARS
            .iter()
            .copied()
            .filter(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
            .collect();
        return format!("the environment ({})", names.join(", "));
    }
    #[cfg(windows)]
    {
        windows::describe()
    }
    #[cfg(not(windows))]
    {
        "the system's settings".to_string()
    }
}

// ── What a route is decided for ─────────────────────────────────────────────────────────────

/// The scheme as HTTP names it (a socket's `wss` is `https`), the host as it is dialled, and the port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Target {
    scheme: &'static str,
    host: String,
    port: u16,
}

impl Target {
    fn parse(url: &str) -> Option<Self> {
        let u = url::Url::parse(url).ok()?;
        let scheme = match u.scheme() {
            "https" | "wss" => "https",
            "http" | "ws" => "http",
            _ => return None,
        };
        let host = match u.host()? {
            url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Ipv6(ip) => ip.to_string(),
        };
        let port = u.port_or_known_default()?;
        Some(Self { scheme, host, port })
    }

    /// The URL a PAC script and the environment's rules are asked about.
    fn url(&self) -> String {
        format!("{}://{}:{}/", self.scheme, bracketed(&self.host), self.port)
    }

    /// A loopback name or address: a developer's hub, never anything a proxy should carry.
    fn is_loopback(&self) -> bool {
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback(),
            Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
            Err(_) => self.host == "localhost" || self.host.ends_with(".localhost"),
        }
    }
}

fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

// ── The environment, and the OS off Windows (reqwest's own reading) ─────────────────────────

/// The variables that put the environment in charge. hyper-util reads them as curl does.
const PROXY_VARS: [&str; 6] = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"];

fn env_configured() -> bool {
    PROXY_VARS.iter().any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
}

/// What reqwest reads when nothing tells it otherwise: the environment, then the OS's settings
/// (macOS's network settings; the user's Internet Options on Windows).
fn system_matcher() -> Arc<Matcher> {
    static CACHE: Cached<Arc<Matcher>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|p| p.into_inner());
    match &*cache {
        Some((at, m)) if at.elapsed() < SETTINGS_TTL => m.clone(),
        _ => {
            let m = Arc::new(Matcher::from_system());
            *cache = Some((Instant::now(), m.clone()));
            m
        }
    }
}

fn matcher_route(matcher: &Matcher, target: &Target) -> Route {
    let Ok(uri) = target.url().parse::<hyper::Uri>() else { return Route::Direct };
    match matcher.intercept(&uri) {
        Some(i) => {
            let authorization = i.basic_auth().and_then(|v| v.to_str().ok()).map(str::to_string);
            proxy_from_uri(i.uri(), authorization).map_or(Route::Direct, Route::Via)
        }
        None => Route::Direct,
    }
}

/// An `http://` proxy URI as a [`Proxy`]. Anything else (a proxy reached over TLS, SOCKS) is not one
/// a socket can be tunnelled through, and gets `None`.
fn proxy_from_uri(uri: &hyper::Uri, authorization: Option<String>) -> Option<Proxy> {
    if uri.scheme_str() != Some("http") {
        return None;
    }
    let host = uri.host()?.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some(Proxy { host, port: uri.port_u16().unwrap_or(80), authorization })
}

// ── Internet Options (read on Windows; the parsing is tested everywhere) ────────────────────

/// Internet Options, as far as a route goes.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct InternetOptions {
    /// "Automatically detect settings": WPAD.
    auto_detect: bool,
    /// "Use setup script": a PAC file's URL.
    pac_url: Option<String>,
    /// "Use a proxy server": `host:port`, or `http=host:port;https=host:port`.
    proxy: Option<String>,
    /// The exceptions: `<local>;*.example.com;10.*`.
    bypass: Option<String>,
    /// The machine's (`ProxySettingsPerUser` = 0) rather than the user's.
    per_machine: bool,
}

/// What WPAD or a PAC script said for a URL. `None`: there was nothing to ask, or the asking failed
/// (Internet Options then falls back to the fixed proxy). `Some(None)`: DIRECT. `Some(Some(list))`:
/// its proxies, the first one first.
#[cfg(any(windows, test))]
type PacAnswer = Option<Option<String>>;

/// The route Internet Options give `target`, with `pac` asking WPAD and the PAC script: automatic
/// detection and the script first, then the fixed proxy unless the bypass list names the target.
#[cfg(any(windows, test))]
fn decide(options: &InternetOptions, target: &Target, pac: impl FnOnce(&InternetOptions, &Target) -> PacAnswer) -> Route {
    if options.auto_detect || options.pac_url.is_some() {
        match pac(options, target) {
            Some(Some(list)) => return pick(&list, target.scheme).map_or(Route::Direct, Route::Via),
            Some(None) => return Route::Direct,
            None => {}
        }
    }
    match &options.proxy {
        Some(list) if !bypassed(options.bypass.as_deref().unwrap_or(""), target) => {
            pick(list, target.scheme).map_or(Route::Direct, Route::Via)
        }
        _ => Route::Direct,
    }
}

/// The proxy a WinINet-style list names for `scheme` (`http` or `https`). The list is `host:port`,
/// `http=host:port;https=host:port`, or a PAC answer's `host:port;host:port`. A proxy named for the
/// scheme wins over one named for every scheme, and otherwise the first one wins. `None` when no entry
/// applies: an `http=`-only list asked about an https URL, or SOCKS alone.
#[cfg(any(windows, test))]
fn pick(list: &str, scheme: &str) -> Option<Proxy> {
    let mut any: Option<Proxy> = None;
    for entry in list.split(|c: char| c == ';' || c.is_whitespace()).map(str::trim).filter(|e| !e.is_empty()) {
        let (kind, addr) = match entry.split_once('=') {
            Some((k, a)) => (Some(k.trim().to_ascii_lowercase()), a.trim()),
            None => (None, entry),
        };
        let Some(proxy) = parse_addr(addr) else { continue };
        match kind.as_deref() {
            Some(k) if k == scheme => return Some(proxy),
            None if any.is_none() => any = Some(proxy),
            _ => {}
        }
    }
    any
}

/// `host:port`, `[v6]:port`, `host` (port 80), with an optional `http://`. A list value written as
/// `https://host:port` still names an HTTP proxy: WinINet never speaks TLS to its proxy.
fn parse_addr(addr: &str) -> Option<Proxy> {
    let lower = addr.to_ascii_lowercase();
    let addr = if lower.starts_with("http://") {
        &addr[7..]
    } else if lower.starts_with("https://") {
        &addr[8..]
    } else {
        addr
    };
    if addr.contains("://") {
        return None;
    }
    let addr = addr.trim_end_matches('/');
    let (host, port) = match addr.strip_prefix('[') {
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().ok()?,
                None if after.is_empty() => 80,
                None => return None,
            };
            (host, port)
        }
        None => match addr.rsplit_once(':') {
            Some((host, p)) if !host.contains(':') => (host, p.parse().ok()?),
            // An IPv6 address without brackets: which colon starts the port is a guess.
            Some(_) => return None,
            None => (addr, 80),
        },
    };
    if host.is_empty() || port == 0 {
        return None;
    }
    Some(Proxy { host: host.to_ascii_lowercase(), port, authorization: None })
}

/// Whether Internet Options' exceptions send `target` straight. Each rule is `<local>` (a name
/// without a dot) or a host pattern with `*` wildcards, each optionally with a scheme and a port.
/// Rules are separated by `;`, as Internet Options writes them, or by `,` and spaces.
#[cfg(any(windows, test))]
fn bypassed(list: &str, target: &Target) -> bool {
    list.split(|c: char| c == ';' || c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .any(|rule| bypass_rule(&rule.to_ascii_lowercase(), target))
}

#[cfg(any(windows, test))]
fn bypass_rule(rule: &str, target: &Target) -> bool {
    if rule == "<local>" {
        return !target.host.contains('.') && target.host.parse::<IpAddr>().is_err();
    }
    if rule.starts_with('<') {
        // `<-loopback>` and the like: loopback is never proxied here anyway.
        return false;
    }
    let rest = match rule.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = match scheme {
                "wss" => "https",
                "ws" => "http",
                s => s,
            };
            if scheme != target.scheme {
                return false;
            }
            rest
        }
        None => rule,
    };
    let rest = rest.trim_end_matches('/');
    let (pattern, port) = split_rule_port(rest);
    if port.is_some_and(|p| p != target.port) {
        return false;
    }
    match pattern.strip_prefix('.') {
        // `.example.com` reads as `*.example.com`, as Chromium reads it.
        Some(suffix) => wildcard(&format!("*.{suffix}"), &target.host),
        None => wildcard(pattern.trim_start_matches('[').trim_end_matches(']'), &target.host),
    }
}

/// A rule's host pattern and its port, if it names one (`*:8443`, `host:8080`, `[v6]:443`).
#[cfg(any(windows, test))]
fn split_rule_port(rule: &str) -> (&str, Option<u16>) {
    if let Some(rest) = rule.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            return (host, after.strip_prefix(':').and_then(|p| p.parse().ok()));
        }
    }
    match rule.rsplit_once(':') {
        Some((host, p)) if !host.contains(':') && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (host, p.parse().ok())
        }
        _ => (rule, None),
    }
}

/// `*` matches any run of characters, everything else itself (the host is lower case already).
#[cfg(any(windows, test))]
fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|b| *b == b'*')
}

/// WinINet's `DefaultConnectionSettings`. It holds a version, a change counter and the flags (1
/// direct, 2 a fixed proxy, 4 a PAC URL, 8 automatic detection). Three length-prefixed strings follow:
/// the proxy, the bypass list and the PAC URL. Nothing after them is read.
#[cfg(any(windows, test))]
fn parse_connection_settings(blob: &[u8]) -> Option<InternetOptions> {
    let dword = |at: usize| -> Option<u32> { Some(u32::from_le_bytes(blob.get(at..at.checked_add(4)?)?.try_into().ok()?)) };
    let flags = dword(8)?;
    let mut at = 12;
    let mut strings = Vec::with_capacity(3);
    for _ in 0..3 {
        let n = usize::try_from(dword(at)?).ok()?;
        let bytes = blob.get(at + 4..(at + 4).checked_add(n)?)?;
        strings.push(String::from_utf8_lossy(bytes).trim().to_string());
        at += 4 + n;
    }
    let [proxy, bypass, pac]: [String; 3] = strings.try_into().ok()?;
    Some(InternetOptions {
        auto_detect: flags & 8 != 0,
        pac_url: (flags & 4 != 0 && !pac.is_empty()).then_some(pac),
        proxy: (flags & 2 != 0 && !proxy.is_empty()).then_some(proxy),
        bypass: (!bypass.is_empty()).then_some(bypass),
        per_machine: true,
    })
}

// ── Windows: reading Internet Options, and asking WPAD and the PAC script ───────────────────

#[cfg(windows)]
mod windows {
    use std::collections::{HashMap, HashSet};
    use std::ptr::{null, null_mut};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{GetLastError, GlobalFree};
    use windows_sys::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrl, WinHttpOpen,
        WinHttpSetTimeouts, ERROR_WINHTTP_LOGIN_FAILURE, WINHTTP_ACCESS_TYPE_NAMED_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
        WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_AUTO_DETECT_TYPE_DHCP,
        WINHTTP_AUTO_DETECT_TYPE_DNS_A, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_PROXY_INFO,
    };
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };

    use super::{decide, parse_connection_settings, Cached, InternetOptions, PacAnswer, Route, Target, SETTINGS_TTL, USER_AGENT};

    /// How long a call waits for WPAD or a PAC script. Past it the call takes the fixed settings, and
    /// the answer, once it comes, serves the calls after it: a slow discovery delays one call by this
    /// much, never more.
    const PAC_WAIT: Duration = Duration::from_secs(3);

    /// How long WPAD's or a script's answer for a server is kept.
    const PAC_TTL: Duration = Duration::from_secs(300);

    const INET_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Internet Settings";
    const INET_POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows\CurrentVersion\Internet Settings";

    pub(super) fn route(target: &Target) -> Route {
        let options = options();
        decide(&options, target, cached_pac)
    }

    pub(super) fn describe() -> String {
        let o = options();
        let whose = if o.per_machine { "the machine's Internet Options" } else { "the user's Internet Options" };
        let mut said = Vec::new();
        if o.auto_detect {
            said.push("automatic detection".to_string());
        }
        if let Some(pac) = &o.pac_url {
            said.push(format!("setup script {pac}"));
        }
        if let Some(proxy) = &o.proxy {
            said.push(format!("proxy {proxy}"));
            if let Some(bypass) = &o.bypass {
                said.push(format!("except {bypass}"));
            }
        }
        if said.is_empty() {
            said.push("direct".to_string());
        }
        format!("{whose}: {}", said.join(", "))
    }

    /// Internet Options as they apply now, read again after [`SETTINGS_TTL`].
    fn options() -> InternetOptions {
        static CACHE: Cached<InternetOptions> = OnceLock::new();
        let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, o)) = &*cache {
            if at.elapsed() < SETTINGS_TTL {
                return o.clone();
            }
        }
        let o = read_options();
        *cache = Some((Instant::now(), o.clone()));
        o
    }

    /// The user's Internet Options as WinHTTP reads them, which is how Chromium (the window) reads
    /// them. When a GPO makes them per machine, the machine's are read from the registry as well.
    ///
    /// ⚠ The machine's own reading wins when the policy is set. If WinHTTP already honours the policy,
    /// the two are the same. If it does not, the machine's settings are the ones WinINet, and with it
    /// the window, uses.
    fn read_options() -> InternetOptions {
        let user = user_options();
        if reg_dword(INET_POLICY_KEY, "ProxySettingsPerUser") == Some(0) {
            if let Some(machine) = machine_options() {
                return machine;
            }
        }
        user
    }

    fn user_options() -> InternetOptions {
        // SAFETY: an all-zero config is the "nothing" WinHTTP expects to fill in.
        let mut c: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid out-pointer. The strings it receives are freed by `take`.
        let ok = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut c) } != 0;
        // SAFETY: each pointer is null or a string WinHTTP allocated for the caller to free.
        let (pac_url, proxy, bypass) = unsafe { (take(c.lpszAutoConfigUrl), take(c.lpszProxy), take(c.lpszProxyBypass)) };
        if !ok {
            return InternetOptions::default();
        }
        InternetOptions { auto_detect: c.fAutoDetect != 0, pac_url, proxy, bypass, per_machine: false }
    }

    /// The machine's settings: WinINet's binary record, or, where only the plain values were written
    /// (as some GPO tooling does), those.
    fn machine_options() -> Option<InternetOptions> {
        let connections = format!(r"{INET_KEY}\Connections");
        if let Some(o) = reg_binary(&connections, "DefaultConnectionSettings").and_then(|b| parse_connection_settings(&b)) {
            return Some(o);
        }
        let proxy = (reg_dword(INET_KEY, "ProxyEnable") == Some(1)).then(|| reg_string(INET_KEY, "ProxyServer")).flatten();
        let pac_url = reg_string(INET_KEY, "AutoConfigURL");
        if proxy.is_none() && pac_url.is_none() {
            return None;
        }
        Some(InternetOptions { auto_detect: false, pac_url, proxy, bypass: reg_string(INET_KEY, "ProxyOverride"), per_machine: true })
    }

    /// What WPAD or the script says for `target`: cached for [`PAC_TTL`], and waited for
    /// [`PAC_WAIT`] at most. While a first answer is being asked for, other calls to the same server
    /// take the fixed settings rather than wait in turn.
    fn cached_pac(options: &InternetOptions, target: &Target) -> PacAnswer {
        struct Cache {
            options: InternetOptions,
            answers: HashMap<Target, (Instant, PacAnswer)>,
            asking: HashSet<Target>,
        }
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
        let cache = || {
            CACHE
                .get_or_init(|| Mutex::new(Cache { options: InternetOptions::default(), answers: HashMap::new(), asking: HashSet::new() }))
                .lock()
                .unwrap_or_else(|p| p.into_inner())
        };
        {
            let mut c = cache();
            if c.options != *options {
                c.options = options.clone();
                c.answers.clear();
                c.asking.clear();
            }
            if let Some((at, answer)) = c.answers.get(target) {
                if at.elapsed() < PAC_TTL {
                    return answer.clone();
                }
            }
            if !c.asking.insert(target.clone()) {
                return None;
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (o, t) = (options.clone(), target.clone());
        let asked = std::thread::Builder::new().name("lgr-proxy-pac".into()).spawn(move || {
            let answer = ask_pac(&o, &t);
            let mut c = cache();
            if c.options == o {
                c.asking.remove(&t);
                c.answers.insert(t, (Instant::now(), answer.clone()));
            }
            let _ = tx.send(answer);
        });
        if asked.is_err() {
            cache().asking.remove(target);
            return None;
        }
        rx.recv_timeout(PAC_WAIT).unwrap_or(None)
    }

    /// WinHTTP's answer for `target` from WPAD and the PAC script, run by the WinHTTP Auto-Proxy
    /// service (out of process, and cached there across the machine).
    fn ask_pac(options: &InternetOptions, target: &Target) -> PacAnswer {
        let mut flags = 0;
        if options.auto_detect {
            flags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
        }
        let pac_url = options.pac_url.as_deref().map(wide);
        if pac_url.is_some() {
            flags |= WINHTTP_AUTOPROXY_CONFIG_URL;
        }
        if flags == 0 {
            return None;
        }
        let agent = wide(USER_AGENT);
        // SAFETY: `agent` outlives the call; null proxy arguments are allowed with NO_PROXY.
        let session = unsafe { WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0) };
        if session.is_null() {
            return None;
        }
        // Resolving, connecting, sending and receiving the script, each bounded.
        // SAFETY: `session` is a live handle.
        unsafe { WinHttpSetTimeouts(session, 5_000, 5_000, 5_000, 10_000) };
        let url = wide(&target.url());
        let mut auto = WINHTTP_AUTOPROXY_OPTIONS {
            dwFlags: flags,
            dwAutoDetectFlags: if options.auto_detect { WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A } else { 0 },
            lpszAutoConfigUrl: pac_url.as_ref().map_or(null(), |u| u.as_ptr()),
            lpvReserved: null_mut(),
            dwReserved: 0,
            fAutoLogonIfChallenged: 0,
        };
        // SAFETY: an all-zero proxy info is what WinHTTP fills in.
        let mut info: WINHTTP_PROXY_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: every pointer is live for the call; WinHTTP allocates the strings in `info`.
        let mut ok = unsafe { WinHttpGetProxyForUrl(session, url.as_ptr(), &mut auto, &mut info) } != 0;
        // A script behind Windows sign-in: asked again with the user's logon, as Microsoft advises
        // (not first, because it costs a round of authentication on every other network).
        // SAFETY: `GetLastError` reads this thread's last error, set by the call above.
        if !ok && unsafe { GetLastError() } == ERROR_WINHTTP_LOGIN_FAILURE {
            auto.fAutoLogonIfChallenged = 1;
            // SAFETY: as above.
            ok = unsafe { WinHttpGetProxyForUrl(session, url.as_ptr(), &mut auto, &mut info) } != 0;
        }
        // SAFETY: `session` is live and closed once.
        unsafe { WinHttpCloseHandle(session) };
        // SAFETY: each is null or allocated by WinHTTP for the caller to free.
        let (list, _bypass) = unsafe { (take(info.lpszProxy), take(info.lpszProxyBypass)) };
        if !ok {
            return None;
        }
        if info.dwAccessType == WINHTTP_ACCESS_TYPE_NAMED_PROXY {
            Some(list)
        } else {
            Some(None)
        }
    }

    /// A NUL-terminated UTF-16 copy of `s`.
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A string WinHTTP allocated, as an owned one, with the original freed. `None` for null or blank.
    ///
    /// # Safety
    /// `p` is null or a NUL-terminated string allocated with `GlobalAlloc`, not used after this.
    unsafe fn take(p: *mut u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        GlobalFree(p.cast());
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    fn reg_dword(key: &str, value: &str) -> Option<u32> {
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let (key, value) = (wide(key), wide(value));
        // SAFETY: the buffers outlive the call and `size` is the size of `data`.
        let rc = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&mut data as *mut u32).cast(), &mut size)
        };
        (rc == 0).then_some(data)
    }

    fn reg_binary(key: &str, value: &str) -> Option<Vec<u8>> {
        let (key, value) = (wide(key), wide(value));
        let mut size = 0u32;
        // SAFETY: a null buffer asks for the size only.
        let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, null_mut(), null_mut(), &mut size) };
        if rc != 0 || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        // SAFETY: `data` holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, null_mut(), data.as_mut_ptr().cast(), &mut size)
        };
        if rc != 0 {
            return None;
        }
        data.truncate(size as usize);
        Some(data)
    }

    fn reg_string(key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut size = 0u32;
        // SAFETY: a null buffer asks for the size only.
        let rc = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) };
        if rc != 0 || !(2..=64 * 1024).contains(&size) {
            return None;
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: `data` holds at least `size` bytes.
        let rc = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, null_mut(), data.as_mut_ptr().cast(), &mut size)
        };
        if rc != 0 {
            return None;
        }
        let end = data.iter().position(|c| *c == 0).unwrap_or(data.len());
        let s = String::from_utf16_lossy(&data[..end]);
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }
}

// ── The tunnel a socket takes through a proxy ───────────────────────────────────────────────

/// A connection to `host:port` through `proxy`, opened with `CONNECT`. A socket to a server behind the
/// machine's proxy starts as this. The TLS and the WebSocket handshake then run inside it, so an
/// inspecting proxy sees them as it sees the window's.
///
/// It comes back with `timeout` as its read timeout, for the handshakes that follow. The caller takes
/// it off again (lgr#811).
pub fn tunnel(proxy: &Proxy, host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    match open_tunnel(proxy, host, port, timeout) {
        Ok(tcp) => {
            note(proxy, None);
            Ok(tcp)
        }
        Err(Failed { why, usable }) => {
            note(proxy, (!usable).then(|| why.clone()));
            Err(why)
        }
    }
}

/// Why a `CONNECT` failed, and whether the proxy itself can be used. One that answered with a status
/// of its own (`403`, `502`) can: that is the network deciding about the server, and the floor does
/// not go around it. One that cannot be reached, is not an HTTP proxy, or wants a sign-in (`407`)
/// cannot.
struct Failed {
    why: String,
    usable: bool,
}

fn open_tunnel(proxy: &Proxy, host: &str, port: u16, timeout: Duration) -> Result<TcpStream, Failed> {
    let unusable = |why: String| Failed { why, usable: false };
    let mut tcp = dial(&proxy.host, proxy.port, timeout)
        .map_err(|e| unusable(format!("proxy_unreachable: {}:{}: {e}", bracketed(&proxy.host), proxy.port)))?;
    tcp.set_read_timeout(Some(timeout)).map_err(|e| unusable(e.to_string()))?;
    tcp.set_write_timeout(Some(timeout)).map_err(|e| unusable(e.to_string()))?;
    let authority = format!("{}:{port}", bracketed(host));
    let mut head = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: {USER_AGENT}\r\n");
    if let Some(auth) = &proxy.authorization {
        head.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    head.push_str("\r\n");
    tcp.write_all(head.as_bytes()).map_err(|e| unusable(format!("proxy_unreachable: {e}")))?;
    match read_status(&mut tcp).map_err(unusable)? {
        200..=299 => {}
        407 => return Err(unusable("proxy_auth_required".into())),
        status => return Err(Failed { why: format!("proxy_refused: CONNECT {authority} answered {status}"), usable: true }),
    }
    tcp.set_write_timeout(None).map_err(|e| unusable(e.to_string()))?;
    Ok(tcp)
}

fn dial(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The status of a proxy's answer to `CONNECT`. Its head is read up to the blank line and no further,
/// because whatever follows belongs to the server.
fn read_status(r: &mut impl Read) -> Result<u16, String> {
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !(head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n")) {
        if head.len() >= 16 * 1024 {
            return Err("proxy_refused: an answer to CONNECT with no end".into());
        }
        match r.read(&mut byte) {
            Ok(0) => return Err("proxy_refused: the proxy closed the connection during CONNECT".into()),
            Ok(_) => head.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("proxy_unreachable: {e}")),
        }
    }
    let line = String::from_utf8_lossy(head.split(|b| *b == b'\n').next().unwrap_or_default()).trim().to_string();
    let mut words = line.split_whitespace();
    match (words.next(), words.next()) {
        (Some(version), Some(code)) if version.starts_with("HTTP/1.") => {
            code.parse().map_err(|_| format!("proxy_refused: {line}"))
        }
        _ => Err(format!("proxy_refused: not an HTTP answer: {line}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn target(url: &str) -> Target {
        Target::parse(url).unwrap()
    }

    fn proxy(host: &str, port: u16) -> Proxy {
        Proxy { host: host.into(), port, authorization: None }
    }

    #[test]
    fn a_target_is_read_as_http_reads_it() {
        assert_eq!(target("wss://LGRAI.app./ws/desktop"), Target { scheme: "https", host: "lgrai.app".into(), port: 443 });
        assert_eq!(target("ws://hub.example:4001/ws"), Target { scheme: "http", host: "hub.example".into(), port: 4001 });
        assert_eq!(target("https://[2001:db8::1]:8443/x"), Target { scheme: "https", host: "2001:db8::1".into(), port: 8443 });
        assert_eq!(target("https://[2001:db8::1]:8443/x").url(), "https://[2001:db8::1]:8443/");
        assert!(Target::parse("ftp://example.com").is_none());
        assert!(Target::parse("not a url").is_none());
    }

    #[test]
    fn loopback_is_never_proxied() {
        for url in ["http://localhost:4001", "https://127.0.0.1", "wss://127.8.9.10/ws", "http://[::1]:4001", "http://[::ffff:127.0.0.1]/", "https://hub.localhost"] {
            assert!(target(url).is_loopback(), "{url}");
            assert_eq!(route_for(url), Route::Direct, "{url}");
        }
        for url in ["https://lgrai.app", "http://10.0.0.1", "https://localhost.example.com"] {
            assert!(!target(url).is_loopback(), "{url}");
        }
    }

    #[test]
    fn a_proxy_list_names_one_proxy_per_scheme() {
        assert_eq!(pick("gw.example:18080", "https"), Some(proxy("gw.example", 18080)));
        assert_eq!(pick("gw.example:18080", "http"), Some(proxy("gw.example", 18080)));
        let split = "http=web.example:80;https=tls.example:8443;ftp=ftp.example:21";
        assert_eq!(pick(split, "https"), Some(proxy("tls.example", 8443)));
        assert_eq!(pick(split, "http"), Some(proxy("web.example", 80)));
        // An http-only list sends https straight, as Internet Options does.
        assert_eq!(pick("http=web.example:80", "https"), None);
        // SOCKS is not spoken.
        assert_eq!(pick("socks=socks.example:1080", "https"), None);
        // A proxy named for the scheme wins over one named for every scheme, wherever it stands.
        assert_eq!(pick("any.example:3128;https=tls.example:8443", "https"), Some(proxy("tls.example", 8443)));
        assert_eq!(pick("any.example:3128;https=tls.example:8443", "http"), Some(proxy("any.example", 3128)));
        // A PAC answer: the first one first.
        assert_eq!(pick("first.example:8080;second.example:8080", "https"), Some(proxy("first.example", 8080)));
        assert_eq!(pick(" HTTPS=Tls.Example:8443 ; ", "https"), Some(proxy("tls.example", 8443)));
    }

    #[test]
    fn a_proxy_address_is_read_as_internet_options_writes_it() {
        assert_eq!(parse_addr("proxy.example"), Some(proxy("proxy.example", 80)));
        assert_eq!(parse_addr("http://proxy.example:3128/"), Some(proxy("proxy.example", 3128)));
        assert_eq!(parse_addr("HTTPS://proxy.example:3128"), Some(proxy("proxy.example", 3128)));
        assert_eq!(parse_addr("[2001:db8::7]:3128"), Some(proxy("2001:db8::7", 3128)));
        assert_eq!(parse_addr("[2001:db8::7]"), Some(proxy("2001:db8::7", 80)));
        assert_eq!(parse_addr("10.1.2.3:8080"), Some(proxy("10.1.2.3", 8080)));
        assert_eq!(parse_addr("socks5://proxy.example:1080"), None);
        assert_eq!(parse_addr("2001:db8::7:3128"), None);
        assert_eq!(parse_addr("proxy.example:0"), None);
        assert_eq!(parse_addr("proxy.example:http"), None);
        assert_eq!(parse_addr(":3128"), None);
    }

    #[test]
    fn the_override_is_read_as_the_settings_page_writes_it() {
        assert_eq!(parse_override(""), Ok(None));
        assert_eq!(parse_override("   "), Ok(None));
        assert_eq!(parse_override("proxy.example:8080"), Ok(Some(proxy("proxy.example", 8080))));
        assert_eq!(parse_override(" HTTP://Proxy.Example:3128/ "), Ok(Some(proxy("proxy.example", 3128))));
        assert_eq!(parse_override("proxy.example"), Ok(Some(proxy("proxy.example", 80))));
        assert_eq!(parse_override("10.1.2.3:8080"), Ok(Some(proxy("10.1.2.3", 8080))));
        assert_eq!(parse_override("http://[2001:db8::7]:3128"), Ok(Some(proxy("2001:db8::7", 3128))));
        // Stored one way, which is also how the page shows it back.
        assert_eq!(normalize_override(" HTTP://Proxy.Example:3128/ ").as_deref(), Ok("http://proxy.example:3128"));
        assert_eq!(normalize_override("[2001:db8::7]:3128").as_deref(), Ok("http://[2001:db8::7]:3128"));
        assert_eq!(normalize_override("  ").as_deref(), Ok(""));
        let credential = with_credential("proxy.example:3128");
        let refused = [
            // No credential: the settings file is plain text and travels in the diagnostics bundle.
            credential.as_str(),
            "lane@proxy.example:3128",
            // TLS to the proxy, and SOCKS, are not spoken.
            "https://proxy.example:3128",
            "socks5://proxy.example:1080",
            // One proxy: not a list, not a rule.
            "http=proxy.example:80",
            "proxy.example:80;other.example:81",
            "proxy.example:80 other.example:81",
            // Not an address.
            "http://",
            "proxy.example:3128/path",
            "proxy.example:3128?x",
            "proxy.example:0",
            "proxy.example:65536",
            "proxy.example:http",
            "2001:db8::7:3128",
            // A Cyrillic о in the name.
            "pr\u{043e}xy.example:3128",
        ];
        for text in refused {
            assert_eq!(parse_override(text), Err(PROXY_INVALID.to_string()), "{text}");
            assert_eq!(normalize_override(text), Err(PROXY_INVALID.to_string()), "{text}");
        }
        // A value written before it was checked clears the override, and says so. (Never a valid one
        // here: the override is global, and the other tests route with it unset.)
        assert_eq!(set_override("https://proxy.example:3128"), Err(PROXY_INVALID.to_string()));
        assert_eq!(override_proxy(), None);
        assert_eq!(set_override(""), Ok(()));
    }

    #[test]
    fn the_override_comes_after_loopback_and_before_the_machine() {
        let over = proxy("override.example", 3128);
        let unasked = |_: &Target| -> Route { panic!("the machine's settings are not asked") };
        for url in ["https://lgrai.app/api/desktop/self", "wss://lgrai.app/ws/desktop", "http://10.0.0.5:4001/"] {
            assert_eq!(route_with(&target(url), Some(over.clone()), unasked), Route::Via(over.clone()), "{url}");
        }
        assert_eq!(route_with(&target("http://127.0.0.1:4001/"), Some(over.clone()), unasked), Route::Direct);
        let machine = Route::Via(proxy("machine.example", 8080));
        assert_eq!(route_with(&target("https://lgrai.app/"), None, |_: &Target| machine.clone()), machine);
    }

    #[test]
    fn the_exceptions_send_their_servers_straight() {
        let lan = target("https://intranet/x");
        let hub = target("https://hub.invalid/api");
        assert!(bypassed("<local>", &lan));
        assert!(!bypassed("<local>", &hub));
        // An address is not a "local" name, dots or not.
        assert!(!bypassed("<local>", &target("http://10.0.0.5:4001")));
        assert!(!bypassed("<local>", &target("http://[fe80::1]:4001")));

        let rules = "*.corp.example; 10.*,.branch.example  https://*.secure.example;*:8443";
        assert!(bypassed(rules, &target("https://pos.corp.example")));
        assert!(!bypassed(rules, &target("https://corp.example")));
        assert!(bypassed(rules, &target("http://10.20.30.40:4001")));
        assert!(!bypassed(rules, &target("http://110.20.30.40")));
        assert!(bypassed(rules, &target("https://till.branch.example")));
        assert!(bypassed(rules, &target("https://a.secure.example")));
        assert!(!bypassed(rules, &target("http://a.secure.example")));
        assert!(bypassed(rules, &target("https://lgrai.app:8443")));
        assert!(!bypassed(rules, &target("https://lgrai.app")));
        assert!(bypassed("*.CORP.Example", &target("https://POS.corp.example")));
        assert!(bypassed("hub.invalid:443", &hub));
        assert!(!bypassed("hub.invalid:8443", &hub));
        assert!(bypassed("[2001:db8::1]", &target("https://[2001:db8::1]/")));
        assert!(!bypassed("", &hub));
        assert!(!bypassed("<-loopback>", &hub));
    }

    #[test]
    fn a_wildcard_matches_runs_of_characters() {
        assert!(wildcard("*", ""));
        assert!(wildcard("*", "anything"));
        assert!(wildcard("a*c", "abbbc"));
        assert!(wildcard("*.example.com", "x.y.example.com"));
        assert!(!wildcard("*.example.com", "example.com"));
        assert!(wildcard("10.*.*.1", "10.2.3.1"));
        assert!(!wildcard("abc", "abcd"));
        assert!(!wildcard("abc*d", "abcxyz"));
    }

    fn options(proxy: Option<&str>, bypass: Option<&str>) -> InternetOptions {
        InternetOptions { proxy: proxy.map(str::to_string), bypass: bypass.map(str::to_string), ..Default::default() }
    }

    #[test]
    fn internet_options_decide_in_their_own_order() {
        let hub = target("https://hub.invalid/api/desktop/v1/enroll");
        let asked = |_: &InternetOptions, _: &Target| -> PacAnswer { panic!("nothing to ask") };

        // Nothing set: straight, as before.
        assert_eq!(decide(&InternetOptions::default(), &hub, asked), Route::Direct);
        // The corporate lane's guest: a fixed proxy for the machine, `<local>` excepted.
        let corp = options(Some("gw.invalid:18080"), Some("<local>"));
        assert_eq!(decide(&corp, &hub, asked), Route::Via(proxy("gw.invalid", 18080)));
        assert_eq!(decide(&corp, &target("http://intranet:4001"), asked), Route::Direct);

        // Automatic detection and a script come first, and their DIRECT is final.
        let auto = InternetOptions { auto_detect: true, ..options(Some("fixed.example:3128"), None) };
        assert_eq!(decide(&auto, &hub, |_, _| Some(Some("pac.example:8080".into()))), Route::Via(proxy("pac.example", 8080)));
        assert_eq!(decide(&auto, &hub, |_, _| Some(None)), Route::Direct);
        // No script found: the fixed proxy, as Internet Options falls back.
        assert_eq!(decide(&auto, &hub, |_, _| None), Route::Via(proxy("fixed.example", 3128)));
        // Automatic detection alone (the Windows default) that finds nothing: straight, as before.
        let default = InternetOptions { auto_detect: true, ..Default::default() };
        assert_eq!(decide(&default, &hub, |_, _| None), Route::Direct);
        // A script's URL is asked about too.
        let pac = InternetOptions { pac_url: Some("http://wpad.corp.example/proxy.pac".into()), ..Default::default() };
        assert_eq!(decide(&pac, &hub, |o, _| o.pac_url.as_ref().map(|_| Some("p.example:80".into()))), Route::Via(proxy("p.example", 80)));
    }

    /// The record exactly as the corporate lane's `corp.ps1` (`ProxyBlob`) writes it for the machine.
    fn lane_blob(flags: u32, proxy: &str, bypass: &str, pac: &str) -> Vec<u8> {
        let mut b = Vec::new();
        for dword in [0x46u32, 1, flags] {
            b.extend_from_slice(&dword.to_le_bytes());
        }
        for s in [proxy, bypass, pac] {
            b.extend_from_slice(&(s.len() as u32).to_le_bytes());
            b.extend_from_slice(s.as_bytes());
        }
        b.extend_from_slice(&[0u8; 32]);
        b
    }

    #[test]
    fn the_machines_record_is_read_as_wininet_writes_it() {
        let o = parse_connection_settings(&lane_blob(3, "gw.invalid:18080", "<local>", "")).unwrap();
        assert_eq!(
            o,
            InternetOptions {
                auto_detect: false,
                pac_url: None,
                proxy: Some("gw.invalid:18080".into()),
                bypass: Some("<local>".into()),
                per_machine: true
            }
        );
        assert_eq!(decide(&o, &target("wss://hub.invalid/ws/desktop"), |_, _| None), Route::Via(proxy("gw.invalid", 18080)));

        // A proxy written down but switched off (flags without 2) is not used.
        let off = parse_connection_settings(&lane_blob(1 | 8, "gw.invalid:18080", "", "")).unwrap();
        assert!(off.auto_detect && off.proxy.is_none());
        let pac = parse_connection_settings(&lane_blob(4, "", "", "http://wpad.example/wpad.dat")).unwrap();
        assert_eq!(pac.pac_url.as_deref(), Some("http://wpad.example/wpad.dat"));

        // Cut short anywhere: nothing, never a guess.
        let full = lane_blob(3, "gw.invalid:18080", "<local>", "");
        for len in [0, 8, 11, 15, 20, 40] {
            assert!(parse_connection_settings(&full[..len]).is_none(), "{len} bytes");
        }
        let mut lying = lane_blob(3, "gw.invalid:18080", "", "");
        lying[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_connection_settings(&lying).is_none());
    }

    /// A proxy URL carrying a user name and password, and the `Proxy-Authorization` it makes. Both are
    /// assembled here, so that no credential-shaped literal exists in the repository (the rule
    /// `logs.rs`'s tests keep for a JWT): a fixture that trips secret scanning teaches a team to wave
    /// real findings away.
    fn with_credential(host_port: &str) -> String {
        ["http://", "lane", ":", "words", "@", host_port].concat()
    }

    fn lane_authorization() -> String {
        use base64::Engine as _;
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(["lane", ":", "words"].concat()))
    }

    #[test]
    fn an_environment_proxy_carries_its_credential_to_the_socket() {
        let m = Matcher::builder().all(with_credential("env-proxy.example:3128")).no("skip.example").build();
        let Route::Via(p) = matcher_route(&m, &target("wss://hub.example/ws/desktop")) else { panic!("not proxied") };
        assert_eq!((p.host.as_str(), p.port), ("env-proxy.example", 3128));
        assert_eq!(p.authorization, Some(lane_authorization()));
        assert_eq!(p.url(), "http://env-proxy.example:3128", "the credential stays out of the URL");
        assert_eq!(matcher_route(&m, &target("https://skip.example/")), Route::Direct);
        // A proxy reached over TLS, or SOCKS, cannot carry a socket: straight.
        let tls = Matcher::builder().all("https://tls-proxy.example:443").build();
        assert_eq!(matcher_route(&tls, &target("https://hub.example/")), Route::Direct);
    }

    /// A proxy on 127.0.0.1 that answers one `CONNECT` with `answer` and gives back what it was asked.
    /// An empty `answer` closes the connection instead.
    fn one_proxy(answer: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if s.read(&mut b).unwrap() == 0 {
                    break;
                }
                head.push(b[0]);
            }
            if answer.is_empty() {
                return String::from_utf8(head).unwrap();
            }
            s.write_all(answer.as_bytes()).unwrap();
            // What the client sends through the tunnel next, echoed once.
            let mut buf = [0u8; 5];
            if s.read_exact(&mut buf).is_ok() {
                s.write_all(&buf).unwrap();
            }
            String::from_utf8(head).unwrap()
        });
        (port, seen)
    }

    #[test]
    fn a_tunnel_asks_connect_and_carries_bytes_after_it() {
        let (port, seen) = one_proxy("HTTP/1.1 200 Connection established\r\nProxy-Agent: test\r\n\r\n");
        let via = Proxy { authorization: Some(lane_authorization()), ..proxy("127.0.0.1", port) };
        let mut tcp = tunnel(&via, "hub.invalid", 443, Duration::from_secs(5)).unwrap();
        tcp.write_all(b"hello").unwrap();
        let mut back = [0u8; 5];
        tcp.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"hello");
        let head = seen.join().unwrap();
        assert!(head.starts_with("CONNECT hub.invalid:443 HTTP/1.1\r\n"), "{head}");
        assert!(head.contains("\r\nHost: hub.invalid:443\r\n"), "{head}");
        assert!(head.contains(&format!("\r\nProxy-Authorization: {}\r\n", lane_authorization())), "{head}");
    }

    /// A proxy address nothing listens on.
    fn nobody() -> Proxy {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        proxy("127.0.0.1", port)
    }

    /// Forget what is known of `p`: a port another test used may come round again.
    fn forget(p: &Proxy) {
        health().remove(&(p.host.clone(), p.port));
    }

    #[test]
    fn a_proxy_that_cannot_be_used_is_passed_over_for_a_while() {
        let hub = |p: &Proxy| tunnel(p, "hub.invalid", 443, Duration::from_secs(5));
        // Each way a proxy cannot be used, as every caller meets it: through `tunnel`.
        let (port, _) = one_proxy("HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM\r\n\r\n");
        let signing_in = proxy("127.0.0.1", port);
        forget(&signing_in);
        assert_eq!(hub(&signing_in).unwrap_err(), "proxy_auth_required");
        assert!(passed_over(&signing_in));
        let (port, _) = one_proxy("SSH-2.0-OpenSSH_9.6\r\n\r\n");
        let not_http = proxy("127.0.0.1", port);
        forget(&not_http);
        assert!(hub(&not_http).is_err());
        assert!(passed_over(&not_http));
        let unreachable = nobody();
        forget(&unreachable);
        assert!(hub(&unreachable).unwrap_err().starts_with("proxy_unreachable: "));
        assert!(passed_over(&unreachable));
        // A proxy that answers for itself is obeyed, not passed over, and remembered as answering.
        let (port, _) = one_proxy("HTTP/1.1 502 Bad Gateway\r\n\r\n");
        let deciding = proxy("127.0.0.1", port);
        forget(&deciding);
        assert!(hub(&deciding).unwrap_err().starts_with("proxy_refused: "));
        assert!(!passed_over(&deciding));
        assert_eq!(known(&deciding), Some(None));
        // One that answers again carries the calls again.
        note(&signing_in, None);
        assert!(!passed_over(&signing_in));
        // And what was learnt lasts HEALTH_TTL, no longer.
        let stale = proxy("stale.example", 3128);
        if let Some(then) = Instant::now().checked_sub(HEALTH_TTL + Duration::from_secs(1)) {
            health().insert((stale.host.clone(), stale.port), (then, Some("proxy_auth_required".into())));
            assert!(!passed_over(&stale));
            assert_eq!(known(&stale), None);
        }
    }

    #[test]
    fn a_client_asks_the_proxy_once_before_it_is_built() {
        let url = "https://hub.invalid/api/desktop/self";
        // A proxy nobody answers on: the client goes straight out, and the next one knows it.
        let unreachable = nobody();
        forget(&unreachable);
        assert_eq!(check(Route::Via(unreachable.clone()), url), Route::Direct);
        assert!(passed_over(&unreachable));
        assert_eq!(check(Route::Via(unreachable), url), Route::Direct);
        // A proxy that carries the call is asked once, with the server the client is for.
        let (port, seen) = one_proxy("HTTP/1.1 200 Connection established\r\n\r\n");
        let carrying = proxy("127.0.0.1", port);
        forget(&carrying);
        assert_eq!(check(Route::Via(carrying.clone()), url), Route::Via(carrying.clone()));
        assert!(seen.join().unwrap().starts_with("CONNECT hub.invalid:443 HTTP/1.1\r\n"));
        // It answered only once: the next client takes what is remembered and asks nothing.
        assert_eq!(check(Route::Via(carrying.clone()), url), Route::Via(carrying));
        assert_eq!(check(Route::Direct, url), Route::Direct);
    }

    #[test]
    fn an_ipv6_server_is_asked_for_in_brackets() {
        let (port, seen) = one_proxy("HTTP/1.0 200 OK\r\n\r\n");
        drop(tunnel(&proxy("127.0.0.1", port), "2001:db8::1", 8443, Duration::from_secs(5)).unwrap());
        assert!(seen.join().unwrap().starts_with("CONNECT [2001:db8::1]:8443 HTTP/1.1\r\n"));
    }

    #[test]
    fn a_proxy_that_refuses_is_reported_as_such() {
        let (port, _) = one_proxy("HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Negotiate\r\n\r\n");
        assert_eq!(tunnel(&proxy("127.0.0.1", port), "hub.invalid", 443, Duration::from_secs(5)).unwrap_err(), "proxy_auth_required");
        let (port, _) = one_proxy("HTTP/1.1 403 Forbidden\r\n\r\n");
        let err = tunnel(&proxy("127.0.0.1", port), "hub.invalid", 443, Duration::from_secs(5)).unwrap_err();
        assert_eq!(err, "proxy_refused: CONNECT hub.invalid:443 answered 403");
        let (port, _) = one_proxy("SSH-2.0-OpenSSH\r\n\r\n");
        let err = tunnel(&proxy("127.0.0.1", port), "hub.invalid", 443, Duration::from_secs(5)).unwrap_err();
        assert!(err.starts_with("proxy_refused: not an HTTP answer"), "{err}");
        let (port, _) = one_proxy("");
        let err = tunnel(&proxy("127.0.0.1", port), "hub.invalid", 443, Duration::from_secs(5)).unwrap_err();
        assert!(err.starts_with("proxy_refused: the proxy closed"), "{err}");
    }

    #[test]
    fn a_proxy_nobody_answers_on_is_unreachable() {
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let err = tunnel(&proxy("127.0.0.1", port), "hub.invalid", 443, Duration::from_secs(2)).unwrap_err();
        assert!(err.starts_with(&format!("proxy_unreachable: 127.0.0.1:{port}:")), "{err}");
    }

    /// What this machine's settings say, read-only: `cargo test -- --ignored this_machine --nocapture`.
    #[test]
    #[ignore]
    fn this_machine() {
        let started = Instant::now();
        println!("settings: {}", describe());
        for url in ["https://lgrai.app/api/health", "wss://lgrai.app/ws/desktop", "http://intranet:4001/"] {
            let t = Instant::now();
            println!("{url} -> {:?} ({} ms)", route_for(url), t.elapsed().as_millis());
        }
        println!("total {} ms", started.elapsed().as_millis());
    }
}
