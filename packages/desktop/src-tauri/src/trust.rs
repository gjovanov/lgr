//! FR-20.31 — one HTTP client, one trust policy per server.
//!
//! - **lgrai.app, and any name a public CA can vouch for:** the OS trust store and the machine's proxy
//!   (FR-14.32), so a TLS-inspecting corporate middlebox whose root came by GPO just works. The proxy
//!   is the one the window follows, for the HTTP clients and the sockets alike (`sysproxy.rs`,
//!   lgr#1014).
//! - **A master** (an on-premises LGR Server, FR-20): the CA it was paired with, and nothing else.
//!   Not the OS store, and never a proxy ("no proxy to the master", FR-20.31). rustls with a root
//!   store holding that one certificate, so the rule is the same on every OS.
//!
//! **How the CA is learned** (FR-20.29). At pairing, [`probe`] fetches it once from the master's LAN
//! ingress (`/__lgr/ca.pem`) over a connection that verifies nothing. It is then checked against the
//! fingerprint the pairing code's link carries, or a person compares the six words with the ones the
//! master's Desktops page shows. From then on every call to that master goes through [`client_for`]
//! and [`ws_connect`], which trust that CA alone. The download is only transport: someone in the
//! middle of it cannot produce a CA that matches the fingerprint.
//!
//! **Pins live in a registry keyed by the server's origin**, filled from the settings at start and on
//! every (re-)pairing ([`set_pin`]). That is how every client in the shell (enrollment, tokens,
//! presence, the bridge, the updater) gets the same policy without each one carrying it.
//!
//! ⚠ **A pin only ever applies to a LAN name** ([`may_pin`]): a private, loopback or link-local
//! address, a single-label name, or a `.local`-style name. No public CA can certify any of those, so
//! a pin never REPLACES public trust. Without that rule a deep link is enough to take over a till: a
//! link is attacker-controlled input, and `lgr://enroll?server=https://lgrai.app&fp=<theirs>`, with
//! the attacker in the middle of the shop's network, would pin the cloud's own name to the
//! attacker's CA. The window would keep showing the real lgrai.app (the webview trusts the OS store)
//! while the fiscal bridge took its commands from the attacker.
//!
//! **A master also asks for the desktop's credential on every request** (FR-20.32): its LAN ingress
//! refuses a request without `X-LGR-Desktop-Token`, the reachability probe, enrollment and token
//! minting aside. [`desktop_headers`] adds it beside the `Authorization` the desktop routes take.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use rustls::pki_types::{pem::PemObject, CertificateDer, ServerName};
use sha2::{Digest, Sha256};

/// Where a master's LAN ingress hands out its CA (`packages/server/src/ingress.rs`).
pub const CA_PATH: &str = "/__lgr/ca.pem";

/// The credential a master's LAN ingress asks every request for (FR-20.32).
pub const DESKTOP_TOKEN_HEADER: &str = "x-lgr-desktop-token";

/// A WebSocket as presence and the bridge hold one.
pub type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

// ── Fingerprints and words ──────────────────────────────────────────────────────────────────

/// A master's CA, as pinned at pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterPin {
    pub ca_pem: String,
    /// `sha256:<base64url of the CA SubjectPublicKeyInfo's SHA-256, no padding>`.
    pub fingerprint: String,
    /// The CA a rotation the master announced will move to (FR-20.30): `(pem, fingerprint)`,
    /// trusted beside the current one until the switch, and then alone (`follow`).
    pub next: Option<(String, String)>,
}

impl MasterPin {
    /// A pin, only if the certificate is the one its fingerprint names.
    pub fn new(ca_pem: &str, fingerprint: &str) -> Result<Self, String> {
        if fingerprint_of_pem(ca_pem)? != fingerprint.trim() {
            return Err("fingerprint_mismatch".into());
        }
        Ok(Self { ca_pem: ca_pem.trim().to_string(), fingerprint: fingerprint.trim().to_string(), next: None })
    }

    /// The same pin, also trusting the announced next CA, only if it is the one its fingerprint names.
    pub fn with_next(mut self, next_pem: &str, next_fingerprint: &str) -> Result<Self, String> {
        if fingerprint_of_pem(next_pem)? != next_fingerprint.trim() {
            return Err("fingerprint_mismatch".into());
        }
        self.next = Some((next_pem.trim().to_string(), next_fingerprint.trim().to_string()));
        Ok(self)
    }
}

// ── Following a rotation (FR-20.30, plan step P1-4) ────────────────────────────────────────────

/// One CA in a master's `/__lgr/ca.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncedCa {
    pub pem: String,
    pub fingerprint: String,
    #[serde(default)]
    pub switch_at: Option<i64>,
}

/// What a master says of its CA: the one in force and, while a rotation is announced, the next one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct CaAnnouncement {
    pub current: AnnouncedCa,
    #[serde(default)]
    pub next: Option<AnnouncedCa>,
}

/// What a pin does with an announcement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Follow {
    /// Nothing new.
    Nothing,
    /// A rotation is announced: trust its next CA beside the current one, from now on.
    Learn(MasterPin, Option<i64>),
    /// The rotation took effect: the next CA is the current one, and the old one is dropped.
    Promote(MasterPin),
    /// The master names a CA this pin knows nothing of. Through the pinned TLS that cannot happen,
    /// so it is reported and nothing is changed.
    Unknown,
}

/// Decide, from what the master says over the pinned TLS, what this pin becomes. ⚠ Only ever with
/// an announcement read through that TLS: anything else could hand the desktop a CA of its choosing.
pub fn follow(pin: &MasterPin, said: &CaAnnouncement) -> Follow {
    if said.current.fingerprint == pin.fingerprint {
        return match &said.next {
            Some(n) if pin.next.as_ref().map(|(_, fp)| fp.as_str()) != Some(n.fingerprint.as_str()) => {
                match pin.clone().with_next(&n.pem, &n.fingerprint) {
                    Ok(next) => Follow::Learn(next, n.switch_at),
                    Err(_) => Follow::Unknown,
                }
            }
            _ => Follow::Nothing,
        };
    }
    match &pin.next {
        Some((pem, fp)) if *fp == said.current.fingerprint => match MasterPin::new(pem, fp) {
            Ok(promoted) => Follow::Promote(promoted),
            Err(_) => Follow::Unknown,
        },
        _ => Follow::Unknown,
    }
}

/// Where a master says what its CA is.
pub const CA_ANNOUNCEMENT_PATH: &str = "/__lgr/ca.json";

/// Ask a paired master about its CA, through the pinned TLS (`client_for`). Blocking.
pub fn ca_announcement(server: &str) -> Result<CaAnnouncement, String> {
    let origin = origin_of(server).ok_or("not a server address")?;
    let client = client_for(server, Duration::from_secs(10))?;
    let res = client.get(format!("{origin}{CA_ANNOUNCEMENT_PATH}")).send().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("{CA_ANNOUNCEMENT_PATH} answered {}", res.status()));
    }
    res.json::<CaAnnouncement>().map_err(|e| e.to_string())
}

/// The one certificate in `pem`. ⚠ Exactly one: what is fingerprinted and what is trusted must be
/// the same certificate, and a bundle would leave the two to whichever block each reader took.
fn single_cert(pem: &str) -> Result<CertificateDer<'static>, String> {
    let bad = || "bad_certificate".to_string();
    let mut certs = CertificateDer::pem_slice_iter(pem.as_bytes());
    let first = certs.next().ok_or_else(bad)?.map_err(|_| bad())?;
    if certs.next().is_some() {
        return Err(bad());
    }
    Ok(first)
}

/// The fingerprint of a certificate: the SHA-256 of its SubjectPublicKeyInfo, written as a pairing
/// code writes it.
pub fn fingerprint_of_pem(pem: &str) -> Result<String, String> {
    use x509_cert::der::{Decode, Encode};
    let der = single_cert(pem)?;
    let cert = x509_cert::Certificate::from_der(der.as_ref()).map_err(|_| "bad_certificate".to_string())?;
    let spki = cert
        .tbs_certificate
        .subject_public_key_info
        .to_der()
        .map_err(|_| "bad_certificate".to_string())?;
    Ok(format!("sha256:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&spki))))
}

/// Whether `fp` is a fingerprint as a pairing code writes it.
pub fn is_fingerprint(fp: &str) -> bool {
    fingerprint_digest(fp).is_some()
}

fn fingerprint_digest(fp: &str) -> Option<[u8; 32]> {
    let b64 = fp.trim().strip_prefix("sha256:")?;
    if b64.len() != 43 || !b64.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(b64).ok()?.try_into().ok()
}

/// The word list the master's API draws from: the same file (`services/biz/desktop/
/// fingerprint-words.txt`), so the two sides cannot disagree about a word.
const WORDS: &str = include_str!("../../../services/src/biz/desktop/fingerprint-words.txt");

/// The six words for a fingerprint (FR-20.29): its first 66 bits, eleven to a word, from BIP-39
/// English. What a person compares with the master's Desktops page for a code typed by hand.
pub fn fingerprint_words(fp: &str) -> Option<Vec<&'static str>> {
    let digest = fingerprint_digest(fp)?;
    let list: Vec<&'static str> = WORDS.lines().map(str::trim).filter(|w| !w.is_empty()).collect();
    if list.len() != 2048 {
        return None;
    }
    let mut bits: u128 = 0;
    for b in &digest[..9] {
        bits = (bits << 8) | u128::from(*b);
    }
    bits >>= 6;
    Some((0..6).rev().map(|k| list[((bits >> (11 * k)) & 0x7ff) as usize]).collect())
}

// ── Which servers may be pinned ─────────────────────────────────────────────────────────────

/// The suffixes no public CA can issue for: mDNS (RFC 6762, what a master's certificate names),
/// home networks (RFC 8375), ICANN's private-use TLD (2024) and loopback names (RFC 6761).
///
/// ⚠ Deliberately short. `.lan`, `.corp` and `.home` are common on shop networks but not reserved,
/// and a TLD delegated later would turn this rule into a hole. A master on such a name is paired by
/// its address instead, which its certificate also names.
const LAN_SUFFIXES: [&str; 4] = ["local", "home.arpa", "internal", "localhost"];

fn lan_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    // 100.64.0.0/10 is shared address space (RFC 6598): carrier NAT and overlay networks.
    ip.is_private() || ip.is_loopback() || ip.is_link_local() || (a == 100 && (b & 0xc0) == 64)
}

fn lan_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    // Unique local fc00::/7, link-local fe80::/10.
    ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
}

/// Whether `server` may be trusted by a pin (see the module note): `https`, on a name no public CA
/// can certify.
pub fn may_pin(server: &str) -> bool {
    let Ok(u) = url::Url::parse(server) else { return false };
    if u.scheme() != "https" && u.scheme() != "wss" {
        return false;
    }
    match u.host() {
        Some(url::Host::Ipv4(ip)) => lan_v4(ip),
        Some(url::Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
            Some(v4) => lan_v4(v4),
            None => lan_v6(ip),
        },
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            !d.is_empty()
                && (!d.contains('.') || LAN_SUFFIXES.iter().any(|s| d == *s || d.ends_with(&format!(".{s}"))))
        }
        None => false,
    }
}

// ── The registry ────────────────────────────────────────────────────────────────────────────

/// A server's origin, with a WebSocket URL read as the HTTP origin it upgrades from: presence and
/// the bridge connect to `wss://` and must find the pin that `https://` was paired under.
fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let scheme = match u.scheme() {
        "https" | "wss" => "https",
        "http" | "ws" => "http",
        _ => return None,
    };
    let host = match u.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => format!("[{ip}]"),
    };
    let port = u.port_or_known_default()?;
    Some(format!("{scheme}://{host}:{port}"))
}

fn pins() -> &'static Mutex<HashMap<String, MasterPin>> {
    static PINS: OnceLock<Mutex<HashMap<String, MasterPin>>> = OnceLock::new();
    PINS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Pin `server`'s origin to `pin`, or forget it with `None`. A pin for a server that may not be
/// pinned, or whose certificate is not the one its fingerprint names, is refused (`false`): the
/// settings file it may have come from is not proof of anything.
pub fn set_pin(server: &str, pin: Option<MasterPin>) -> bool {
    let Some(origin) = origin_of(server) else { return false };
    let mut map = pins().lock().unwrap_or_else(|p| p.into_inner());
    match pin {
        Some(p) => {
            if !may_pin(server) || MasterPin::new(&p.ca_pem, &p.fingerprint).is_err() {
                return false;
            }
            map.insert(origin, p);
        }
        None => {
            map.remove(&origin);
        }
    }
    true
}

/// The pin for `server`, if it is a master this desktop was paired with.
pub fn pin_for(server: &str) -> Option<MasterPin> {
    pins().lock().unwrap_or_else(|p| p.into_inner()).get(&origin_of(server)?).cloned()
}

// ── Clients ─────────────────────────────────────────────────────────────────────────────────

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub(crate) fn rustls_config(pin: &MasterPin) -> Result<rustls::ClientConfig, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(single_cert(&pin.ca_pem)?).map_err(|_| "bad_certificate".to_string())?;
    // FR-20.30: through an announced rotation's week, the next CA too, so its switch drops no one.
    if let Some((next_pem, _)) = &pin.next {
        roots.add(single_cert(next_pem)?).map_err(|_| "bad_certificate".to_string())?;
    }
    Ok(rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

/// The TLS a client of `server` must use when it is a paired master: the pinned CA alone. `None`
/// means the server is not one, and the OS store applies. The updater plugin builds its own client
/// and takes this through `configure_client`.
pub fn pinned_tls(server: &str) -> Result<Option<rustls::ClientConfig>, String> {
    pin_for(server).map(|p| rustls_config(&p)).transpose()
}

/// The one HTTP client for `server`: pinned to its CA and never proxied when it is a paired master,
/// the OS store and the machine's proxy (`sysproxy.rs`) otherwise.
pub fn client_for(server: &str, timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    let builder = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(concat!("lgr-desktop/", env!("CARGO_PKG_VERSION")));
    let builder = match pinned_tls(server)? {
        None => crate::sysproxy::reqwest_proxy(builder, server),
        Some(tls) => builder.no_proxy().use_preconfigured_tls(tls),
    };
    builder.build().map_err(|_| "client_build_failed".to_string())
}

/// Add a desktop's credential to a request: `Authorization` as the desktop routes take it, and for a
/// master also `X-LGR-Desktop-Token`, which its LAN ingress asks every request for (FR-20.32).
pub fn desktop_headers(
    builder: reqwest::blocking::RequestBuilder,
    server: &str,
    token: &str,
) -> reqwest::blocking::RequestBuilder {
    let builder = builder.bearer_auth(token);
    if pin_for(server).is_some() {
        builder.header(DESKTOP_TOKEN_HEADER, token)
    } else {
        builder
    }
}

/// A WebSocket to `url` (`wss://…`) with the same trust as [`client_for`]: pinned to the master's CA,
/// straight to it and carrying its desktop credential, or through the OS store for anything else, and
/// through the machine's proxy when it has one for `url` (lgr#1014).
///
/// ⚠ The socket comes back blocking and with NO read timeout, as `tungstenite::connect`'s does: the
/// handshake's own is taken off again. Its user hands it to `socket::HubSocket`, which is the only
/// thing that reads it, and never with a receive timeout (lgr#811): on Windows a receive that times
/// out as a frame arrives loses that frame.
pub fn ws_connect(url: &str, token: &str) -> Result<Socket, String> {
    use tungstenite::client::IntoClientRequest;
    let Some(pin) = pin_for(url) else {
        return ws_connect_routed(url, crate::sysproxy::route_for(url));
    };
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    request
        .headers_mut()
        .insert(DESKTOP_TOKEN_HEADER, token.parse().map_err(|_| "bad_token".to_string())?);

    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    let name = server_name(&parsed)?;
    let tcp = connect_tcp(&parsed, Duration::from_secs(10))?;
    tcp.set_read_timeout(Some(Duration::from_secs(15))).map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(Arc::new(rustls_config(&pin)?), name).map_err(|e| e.to_string())?;
    let tls = rustls::StreamOwned::new(conn, tcp);
    let (socket, _) = tungstenite::client(request, tungstenite::stream::MaybeTlsStream::Rustls(tls)).map_err(handshake_error)?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = socket.get_ref() {
        s.get_ref().set_read_timeout(None).map_err(|e| e.to_string())?;
    }
    Ok(socket)
}

/// A socket to a server that is not a paired master, by `route` (lgr#1014). A proxy the shell cannot
/// use is passed over, and the socket goes straight out as it did before (`sysproxy.rs`'s floor). A
/// proxy that answers and refuses is obeyed.
fn ws_connect_routed(url: &str, route: crate::sysproxy::Route) -> Result<Socket, String> {
    let straight = || tungstenite::connect(url).map(|(socket, _)| socket).map_err(|e| e.to_string());
    match route {
        crate::sysproxy::Route::Direct => straight(),
        crate::sysproxy::Route::Via(proxy) => match ws_connect_via(url, &proxy, None) {
            Err(e) if crate::sysproxy::passed_over(&proxy) => straight().map_err(|d| format!("{e}; straight out: {d}")),
            result => result,
        },
    }
}

/// [`ws_connect`] through `proxy` (lgr#1014). A `CONNECT` tunnel comes first. Inside it run the
/// platform's TLS, which is what `tungstenite::connect` uses (the OS store, or `connector` in tests),
/// and then the WebSocket handshake. An inspecting proxy therefore reads the socket as it reads every
/// other call.
fn ws_connect_via(url: &str, proxy: &crate::sysproxy::Proxy, connector: Option<tungstenite::Connector>) -> Result<Socket, String> {
    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    let host = match parsed.host().ok_or("invalid_server_url")? {
        url::Host::Domain(d) => d.to_string(),
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => ip.to_string(),
    };
    let port = parsed.port_or_known_default().ok_or("invalid_server_url")?;
    let tcp = crate::sysproxy::tunnel(proxy, &host, port, Duration::from_secs(10))?;
    tcp.set_read_timeout(Some(Duration::from_secs(15))).map_err(|e| e.to_string())?;
    let (socket, _) = tungstenite::client_tls_with_config(url, tcp, None, connector).map_err(handshake_error)?;
    let tcp = match socket.get_ref() {
        tungstenite::stream::MaybeTlsStream::Plain(s) => s,
        tungstenite::stream::MaybeTlsStream::NativeTls(s) => s.get_ref(),
        tungstenite::stream::MaybeTlsStream::Rustls(s) => s.get_ref(),
        _ => return Err("unknown_transport".into()),
    };
    tcp.set_read_timeout(None).map_err(|e| e.to_string())?;
    Ok(socket)
}

fn handshake_error<S>(e: tungstenite::HandshakeError<S>) -> String
where
    S: tungstenite::handshake::HandshakeRole,
{
    match e {
        tungstenite::HandshakeError::Failure(f) => f.to_string(),
        tungstenite::HandshakeError::Interrupted(_) => "handshake_interrupted".to_string(),
    }
}

/// The name TLS checks the master's certificate against. ⚠ An address is an address: rustls checks
/// it against the certificate's IP entries, which is what a master's certificate carries for its LAN
/// addresses (`packages/server/src/certs.rs`).
fn server_name(u: &url::Url) -> Result<ServerName<'static>, String> {
    match u.host().ok_or("invalid_server_url")? {
        url::Host::Ipv4(ip) => Ok(ServerName::IpAddress(IpAddr::V4(ip).into())),
        url::Host::Ipv6(ip) => Ok(ServerName::IpAddress(IpAddr::V6(ip).into())),
        url::Host::Domain(d) => ServerName::try_from(d.to_string()).map_err(|_| "invalid_server_url".to_string()),
    }
}

fn connect_tcp(u: &url::Url, timeout: Duration) -> Result<TcpStream, String> {
    let addrs = u.socket_addrs(|| None).map_err(|_| "server_unreachable".to_string())?;
    let mut last = "server_unreachable".to_string();
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

// ── Pairing ─────────────────────────────────────────────────────────────────────────────────

/// What a server is, as far as trusting it goes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ServerKind {
    /// A name a public CA can vouch for (lgrai.app): the OS store decides. Nothing was fetched.
    Public,
    /// A LAN name that hands out no LGR Server CA: a developer's hub on loopback, or a server the OS
    /// store already trusts. The OS store decides.
    Plain,
    /// An LGR Server on this network. Trusted only once its fingerprint is confirmed.
    #[serde(rename_all = "camelCase")]
    Master {
        fingerprint: String,
        words: Vec<&'static str>,
        #[serde(skip)]
        ca_pem: String,
    },
}

/// Ask `server` what it is: for a LAN name, fetch its CA over a connection that verifies nothing,
/// and say what that CA is.
///
/// ⚠ Nothing fetched here is trusted until its fingerprint is compared: with the pairing code's `fp`,
/// or by a person with the six words. Only the CA is fetched; no credential goes this way.
pub fn probe(server: &str) -> Result<ServerKind, String> {
    if !may_pin(server) {
        return Ok(ServerKind::Public);
    }
    let unverified = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Unverified(provider())))
        .with_no_client_auth();
    let res = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("lgr-desktop/", env!("CARGO_PKG_VERSION")))
        .no_proxy()
        .use_preconfigured_tls(unverified)
        .build()
        .map_err(|_| "client_build_failed".to_string())?
        .get(format!("{}{CA_PATH}", server.trim_end_matches('/')))
        .send()
        .map_err(|e| if e.is_timeout() { "server_timeout".to_string() } else { "server_unreachable".to_string() })?;
    if !res.status().is_success() {
        return Ok(ServerKind::Plain);
    }
    // A certificate is a few kilobytes; anything much bigger is not one.
    let body = res.text().map_err(|_| "server_unreachable".to_string())?;
    if body.len() > 16 * 1024 {
        return Ok(ServerKind::Plain);
    }
    match fingerprint_of_pem(&body) {
        Ok(fingerprint) => {
            let words = fingerprint_words(&fingerprint).ok_or("bad_certificate")?;
            Ok(ServerKind::Master { fingerprint, words, ca_pem: body.trim().to_string() })
        }
        // An SPA shell, a 200 that is not a certificate: not an LGR Server's LAN ingress.
        Err(_) => Ok(ServerKind::Plain),
    }
}

/// The pin for pairing with `server`, once its CA is shown to be the one `fp` names (FR-20.29).
///
/// ⚠ The CA is fetched again HERE, never taken from the page: the page only says which fingerprint a
/// person confirmed (or the link carried), and what this desktop then trusts is what the server
/// itself hands out and that fingerprint names.
pub fn confirm(server: &str, fp: &str) -> Result<MasterPin, String> {
    if !is_fingerprint(fp) {
        return Err("invalid_fingerprint".into());
    }
    if !may_pin(server) {
        return Err("pin_not_allowed".into());
    }
    match probe(server)? {
        ServerKind::Master { fingerprint, ca_pem, .. } if fingerprint == fp.trim() => MasterPin::new(&ca_pem, &fingerprint),
        ServerKind::Master { .. } => Err("fingerprint_mismatch".into()),
        ServerKind::Public | ServerKind::Plain => Err("not_a_master".into()),
    }
}

/// The probe's verifier: accepts any certificate, still checks the handshake's signatures. ⚠ Used for
/// one unauthenticated GET of a public certificate, and for nothing else.
#[derive(Debug)]
struct Unverified(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for Unverified {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vector `packages/tests/src/unit/fingerprint-words.test.ts` holds the API to: the two sides
    /// draw the same words, or one of the two tests fails.
    const VECTOR: (&str, [&str; 6]) = (
        "sha256:J4_WvnqzMeCTJR5MsUknM6BG3BhVB2WJ7UdM0ERAY5k",
        ["chest", "leaf", "question", "voice", "credit", "utility"],
    );

    /// A throwaway CA made for these tests with `openssl req -x509 -newkey ec` (P-256, like a
    /// master's), its key discarded. `test-ca.fp` was computed with `openssl pkey -pubin -outform der |
    /// openssl dgst -sha256`, independently of the code under test.
    const CA_PEM: &str = include_str!("../testdata/test-ca.pem");

    /// A fresh CA certificate and its fingerprint, as a master makes one.
    fn new_ca() -> (String, String) {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        p.distinguished_name.push(rcgen::DnType::CommonName, "rotation test CA");
        let pem = p.self_signed(&key).unwrap().pem();
        let fp = fingerprint_of_pem(&pem).unwrap();
        (pem, fp)
    }

    fn said(current: &(String, String), next: Option<&(String, String)>) -> CaAnnouncement {
        let ca = |(pem, fp): &(String, String)| AnnouncedCa { pem: pem.clone(), fingerprint: fp.clone(), switch_at: Some(1_900_000_000) };
        CaAnnouncement { current: ca(current), next: next.map(ca) }
    }

    #[test]
    fn a_next_ca_is_taken_only_as_the_certificate_its_fingerprint_names() {
        let (a, b) = (new_ca(), new_ca());
        let pin = MasterPin::new(&a.0, &a.1).unwrap();
        assert!(pin.clone().with_next(&b.0, &a.1).is_err(), "another certificate's fingerprint");
        let both = pin.with_next(&b.0, &b.1).unwrap();
        assert_eq!(both.next.as_ref().map(|(_, fp)| fp.as_str()), Some(b.1.as_str()));
        rustls_config(&both).unwrap();
    }

    #[test]
    fn a_rotation_is_learnt_then_promoted_and_nothing_else_is_taken() {
        let (now, next, stranger) = (new_ca(), new_ca(), new_ca());
        let pin = MasterPin::new(&now.0, &now.1).unwrap();

        // Nothing announced.
        assert_eq!(follow(&pin, &said(&now, None)), Follow::Nothing);
        // Announced: learnt, with when the switch is due.
        let Follow::Learn(learnt, at) = follow(&pin, &said(&now, Some(&next))) else { panic!("not learnt") };
        assert_eq!(at, Some(1_900_000_000));
        assert_eq!(learnt.fingerprint, now.1, "the current CA stays in force");
        assert_eq!(learnt.next.as_ref().map(|(_, fp)| fp.clone()), Some(next.1.clone()));
        // Announced again: already known.
        assert_eq!(follow(&learnt, &said(&now, Some(&next))), Follow::Nothing);
        // The switch took effect: the next CA alone.
        let Follow::Promote(promoted) = follow(&learnt, &said(&next, None)) else { panic!("not promoted") };
        assert_eq!((promoted.fingerprint.as_str(), promoted.next.is_none()), (next.1.as_str(), true));

        // A CA this pin never heard of is never taken, current or next.
        assert_eq!(follow(&pin, &said(&stranger, None)), Follow::Unknown);
        assert_eq!(follow(&pin, &said(&stranger, Some(&next))), Follow::Unknown);
        // Nor is a next CA whose certificate is not the one its fingerprint names.
        let forged = (next.0.clone(), stranger.1.clone());
        assert_eq!(follow(&pin, &said(&now, Some(&forged))), Follow::Unknown);
    }
    const CA_FP: &str = include_str!("../testdata/test-ca.fp");

    #[test]
    fn the_words_are_the_masters_words() {
        assert_eq!(fingerprint_words(VECTOR.0).unwrap(), VECTOR.1);
        let zero = format!("sha256:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0u8; 32]));
        assert_eq!(fingerprint_words(&zero).unwrap(), ["abandon"; 6]);
    }

    #[test]
    fn the_word_file_is_bip39_english() {
        // ⚠ Hashed with LF line ends, which is what `.gitattributes` keeps the file at on every
        // checkout. A CRLF checkout would still read the same words (`lines()`), but not this hash.
        assert_eq!(WORDS.lines().filter(|w| !w.trim().is_empty()).count(), 2048);
        assert_eq!(
            format!("{:x}", Sha256::digest(WORDS.replace("\r\n", "\n").as_bytes())),
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
    }

    #[test]
    fn only_a_fingerprint_is_one() {
        assert!(is_fingerprint(VECTOR.0));
        for bad in [
            "",
            "sha256:",
            "sha1:J4_WvnqzMeCTJR5MsUknM6BG3BhVB2WJ7UdM0ERAY5k",
            "sha256:J4/WvnqzMeCTJR5MsUknM6BG3BhVB2WJ7UdM0ERAY5k",
            "sha256:J4_Wvnqz",
        ] {
            assert!(!is_fingerprint(bad), "{bad}");
            assert!(fingerprint_words(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_certificates_fingerprint_is_its_public_keys() {
        assert_eq!(fingerprint_of_pem(CA_PEM).unwrap(), CA_FP.trim());
        assert!(MasterPin::new(CA_PEM, CA_FP).is_ok());
        assert_eq!(MasterPin::new(CA_PEM, VECTOR.0), Err("fingerprint_mismatch".into()));
        // Exactly one certificate: what is fingerprinted is what is trusted.
        assert!(fingerprint_of_pem(&format!("{CA_PEM}\n{CA_PEM}")).is_err());
        assert!(fingerprint_of_pem("").is_err());
        assert!(fingerprint_of_pem("<!doctype html><html></html>").is_err());
    }

    #[test]
    fn only_a_lan_name_may_be_pinned() {
        for ok in [
            "https://192.168.1.10:4443",
            "https://10.0.0.5",
            "https://172.16.0.1:4443",
            "https://100.64.1.2:4443",
            "https://127.0.0.1:4443",
            "https://169.254.10.10",
            "https://[::1]:4443",
            "https://[fd12:3456::1]:4443",
            "https://[fe80::1]",
            "https://[::ffff:192.168.1.10]",
            "https://kasa-1:4443",
            "https://kasa-1.local:4443",
            "https://KASA-1.LOCAL.",
            "https://server.home.arpa",
            "https://lgr.shop.internal",
            "https://localhost:4443",
            "wss://192.168.1.10:4443/ws/desktop",
        ] {
            assert!(may_pin(ok), "should allow {ok}");
        }
        for no in [
            // The cloud, and anything else a public CA can certify: a pin must never replace that.
            "https://lgrai.app",
            "https://lgrai.app.",
            "https://example.com",
            "https://kasa-1.shop.lan",
            "https://8.8.8.8",
            "https://[2001:4860::8888]",
            "https://[::ffff:8.8.8.8]",
            "https://100.128.0.1",
            // Not TLS, so nothing to pin.
            "http://192.168.1.10:4001",
            "http://localhost:4001",
            "not a url",
        ] {
            assert!(!may_pin(no), "should refuse {no}");
        }
    }

    #[test]
    fn a_pin_is_per_origin_and_reaches_the_sockets() {
        let pin = MasterPin::new(CA_PEM, CA_FP).unwrap();
        assert!(set_pin("https://192.168.77.10:4443/somewhere", Some(pin.clone())));
        assert_eq!(pin_for("https://192.168.77.10:4443/api/desktop/v1/token"), Some(pin.clone()));
        // Presence and the bridge connect to wss:// on the same origin.
        assert_eq!(pin_for("wss://192.168.77.10:4443/ws/fiscal-bridge"), Some(pin.clone()));
        assert_eq!(pin_for("https://192.168.77.10:4444"), None);
        assert_eq!(pin_for("http://192.168.77.10:4443"), None);
        assert_eq!(pin_for("https://lgrai.app"), None);
        assert!(set_pin("https://192.168.77.10:4443", None));
        assert_eq!(pin_for("https://192.168.77.10:4443"), None);
    }

    #[test]
    fn a_pin_that_proves_nothing_is_refused() {
        let pin = MasterPin::new(CA_PEM, CA_FP).unwrap();
        // ⚠ The deep-link attack: the cloud's own name, pinned to someone's CA.
        assert!(!set_pin("https://lgrai.app", Some(pin.clone())));
        assert_eq!(pin_for("https://lgrai.app"), None);
        // A settings file whose certificate is not the one its fingerprint names.
        let forged = MasterPin { ca_pem: CA_PEM.into(), fingerprint: VECTOR.0.into(), next: None };
        assert!(!set_pin("https://192.168.77.11:4443", Some(forged)));
        assert_eq!(pin_for("https://192.168.77.11:4443"), None);
    }

    #[test]
    fn a_pinned_client_builds_for_a_master_and_not_for_the_cloud() {
        let pin = MasterPin::new(CA_PEM, CA_FP).unwrap();
        assert!(set_pin("https://192.168.77.12:4443", Some(pin)));
        assert!(pinned_tls("https://192.168.77.12:4443").unwrap().is_some());
        assert!(pinned_tls("https://lgrai.app").unwrap().is_none());
        // ⚠ Building the pinned client is where a rustls mismatch between this crate and reqwest
        // would show: `use_preconfigured_tls` takes `Any` and fails at build time, not compile time.
        assert!(client_for("https://192.168.77.12:4443", Duration::from_secs(5)).is_ok());
        assert!(client_for("https://lgrai.app", Duration::from_secs(5)).is_ok());
        set_pin("https://192.168.77.12:4443", None);
    }

    #[test]
    fn a_public_name_is_never_probed() {
        // No network: the answer comes from the name alone.
        assert_eq!(probe("https://lgrai.app"), Ok(ServerKind::Public));
        assert_eq!(probe("https://example.com:8443"), Ok(ServerKind::Public));
    }

    #[test]
    fn pairing_refuses_before_it_fetches_anything() {
        // No network either: a bad fingerprint, or a name a pin may not apply to, is refused first.
        assert_eq!(confirm("https://192.168.77.13:4443", "sha256:nope"), Err("invalid_fingerprint".into()));
        assert_eq!(confirm("https://lgrai.app", VECTOR.0), Err("pin_not_allowed".into()));
        assert_eq!(confirm("http://localhost:4001", VECTOR.0), Err("pin_not_allowed".into()));
    }

    #[test]
    fn a_masters_kind_names_its_words_and_never_its_certificate() {
        let kind = ServerKind::Master { fingerprint: VECTOR.0.into(), words: VECTOR.1.to_vec(), ca_pem: CA_PEM.into() };
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(json["kind"], "master");
        assert_eq!(json["fingerprint"], VECTOR.0);
        assert_eq!(json["words"][0], "chest");
        assert!(json.get("caPem").is_none() && json.get("ca_pem").is_none());
        assert_eq!(serde_json::to_value(ServerKind::Public).unwrap()["kind"], "public");
    }

    /// A WebSocket server on 127.0.0.1 that says `hello` (over TLS when given a configuration), and a
    /// proxy in front of it that carries one `CONNECT` through and hands back the head it was asked
    /// with. Returns the server's port, the proxy's, and that head.
    fn hub_behind_a_proxy(tls: Option<Arc<rustls::ServerConfig>>) -> (u16, u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        use std::net::{Shutdown, TcpListener};
        fn greet<S: Read + Write>(mut ws: tungstenite::WebSocket<S>) {
            ws.send(tungstenite::Message::Text("hello".into())).unwrap();
            while ws.read().is_ok() {}
        }
        let hub = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let hub_port = hub.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = hub.accept().unwrap();
            match tls {
                None => greet(tungstenite::accept(stream).unwrap()),
                Some(config) => {
                    let tls = rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), stream);
                    greet(tungstenite::accept(tls).unwrap())
                }
            }
        });
        let proxy = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let proxy_port = proxy.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut client, _) = proxy.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                client.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let upstream = std::net::TcpStream::connect(head.split_whitespace().nth(1).unwrap()).unwrap();
            tx.send(head).unwrap();
            client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap();
            let (mut from_client, mut to_upstream) = (client.try_clone().unwrap(), upstream.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_client, &mut to_upstream);
                let _ = to_upstream.shutdown(Shutdown::Write);
            });
            let (mut from_upstream, mut to_client) = (upstream, client);
            let _ = std::io::copy(&mut from_upstream, &mut to_client);
            let _ = to_client.shutdown(Shutdown::Write);
        });
        (hub_port, proxy_port, rx)
    }

    fn local_proxy(port: u16) -> crate::sysproxy::Proxy {
        crate::sysproxy::Proxy { host: "127.0.0.1".into(), port, authorization: None }
    }

    #[test]
    fn a_socket_goes_through_the_machines_proxy() {
        let (hub, proxy, asked) = hub_behind_a_proxy(None);
        let mut socket = ws_connect_via(&format!("ws://127.0.0.1:{hub}/ws/desktop"), &local_proxy(proxy), None).unwrap();
        assert_eq!(socket.read().unwrap(), tungstenite::Message::Text("hello".into()));
        let head = asked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with(&format!("CONNECT 127.0.0.1:{hub} HTTP/1.1\r\n")), "{head}");
        // ⚠ lgr#811: the socket its user reads carries no receive timeout.
        let tungstenite::stream::MaybeTlsStream::Plain(tcp) = socket.get_ref() else { panic!("not plain") };
        assert_eq!(tcp.read_timeout().unwrap(), None);
    }

    #[test]
    fn a_tls_socket_runs_its_tls_inside_the_tunnel() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()]).unwrap().self_signed(&key).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()))
            .unwrap();
        let (hub, proxy, asked) = hub_behind_a_proxy(Some(Arc::new(config)));
        // ⚠ The OS store cannot be taught a test certificate. What is under test is that the
        // platform's TLS (SChannel on Windows) runs INSIDE the tunnel, which is where a proxy that
        // inspects TLS reads it, and that the socket comes back as presence and the bridge read it.
        let connector = native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).build().unwrap();
        let url = format!("wss://127.0.0.1:{hub}/ws/fiscal-bridge");
        let mut socket = ws_connect_via(&url, &local_proxy(proxy), Some(tungstenite::Connector::NativeTls(connector))).unwrap();
        assert_eq!(socket.read().unwrap(), tungstenite::Message::Text("hello".into()));
        assert!(asked.recv_timeout(Duration::from_secs(5)).unwrap().starts_with(&format!("CONNECT 127.0.0.1:{hub} ")));
        let tungstenite::stream::MaybeTlsStream::NativeTls(tls) = socket.get_ref() else { panic!("not the platform's TLS") };
        assert_eq!(tls.get_ref().read_timeout().unwrap(), None);
        assert!(crate::socket::HubSocket::new(socket).is_ok());
    }

    #[test]
    fn a_proxy_that_refuses_the_socket_says_so() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = listener.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM\r\n\r\n");
        });
        let err = ws_connect_via("wss://hub.invalid/ws/desktop", &local_proxy(port), None).unwrap_err();
        assert_eq!(err, "proxy_auth_required");
    }

    /// A proxy on 127.0.0.1 that answers one `CONNECT` with `answer`.
    fn answering_proxy(answer: &'static [u8]) -> crate::sysproxy::Proxy {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = listener.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = s.read(&mut b);
            let _ = s.write_all(answer);
        });
        local_proxy(port)
    }

    #[test]
    fn a_socket_goes_straight_out_when_the_proxy_cannot_be_used() {
        use crate::sysproxy::{passed_over, Route};
        // A proxy that wants a Windows sign-in is passed over, and the socket reaches its hub straight,
        // as every socket did before lgr#1014.
        let (hub, _, _) = hub_behind_a_proxy(None);
        let url = format!("ws://127.0.0.1:{hub}/ws/desktop");
        let signing_in = answering_proxy(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Negotiate\r\n\r\n");
        let mut socket = ws_connect_routed(&url, Route::Via(signing_in.clone())).unwrap();
        assert_eq!(socket.read().unwrap(), tungstenite::Message::Text("hello".into()));
        assert!(passed_over(&signing_in));
        // A proxy that answers and refuses is the network deciding: obeyed, never gone around.
        let forbidding = answering_proxy(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        let err = ws_connect_routed(&url, Route::Via(forbidding.clone())).unwrap_err();
        assert!(err.starts_with(&format!("proxy_refused: CONNECT 127.0.0.1:{hub} answered 403")), "{err}");
        assert!(!passed_over(&forbidding));
    }

    /// Against a real LGR Server (set `LGR_TEST_MASTER` to its LAN URL and `LGR_TEST_MASTER_FP` to the
    /// fingerprint its Desktops page shows): the probe finds the CA, and the pinned client and socket
    /// reach it. `cargo test -- --ignored a_real_master`.
    /// P1-4 end to end: a real master (`LGR_E2E_MASTER`, its CA `LGR_E2E_CA_FP`) rotates its CA, in two
    /// phases the harness runs around `lgr-server ca rotate` and the switch (`LGR_E2E_PHASE`). The pin
    /// learnt in the first is carried to the second in `LGR_E2E_PIN_FILE`.
    #[test]
    #[ignore]
    fn a_real_master_rotates() {
        let server = std::env::var("LGR_E2E_MASTER").expect("LGR_E2E_MASTER");
        let file = std::env::var("LGR_E2E_PIN_FILE").expect("LGR_E2E_PIN_FILE");
        match std::env::var("LGR_E2E_PHASE").as_deref() {
            Ok("learn") => {
                let fp = std::env::var("LGR_E2E_CA_FP").expect("LGR_E2E_CA_FP");
                let pin = confirm(&server, &fp).expect("pairing's check of the CA");
                set_pin(&server, Some(pin.clone()));
                let said = ca_announcement(&server).expect("ca.json through the pinned TLS");
                let Follow::Learn(learnt, at) = follow(&pin, &said) else { panic!("no rotation announced: {said:?}") };
                assert!(at.is_some(), "the switch time comes with it");
                let (next_pem, next_fp) = learnt.next.clone().unwrap();
                std::fs::write(&file, serde_json::json!({ "pem": learnt.ca_pem, "fp": learnt.fingerprint, "nextPem": next_pem, "nextFp": next_fp }).to_string()).unwrap();
                println!("LEARNT next={next_fp}");
            }
            Ok("promote") => {
                let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
                let old = MasterPin::new(saved["pem"].as_str().unwrap(), saved["fp"].as_str().unwrap()).unwrap();
                let pin = old.clone().with_next(saved["nextPem"].as_str().unwrap(), saved["nextFp"].as_str().unwrap()).unwrap();
                set_pin(&server, Some(pin.clone()));
                // Through the switch: the pin that learnt the next CA still reaches the master.
                let said = ca_announcement(&server).expect("the learnt pin reaches the master after the switch");
                let Follow::Promote(promoted) = follow(&pin, &said) else { panic!("not switched: {said:?}") };
                assert_eq!(promoted.fingerprint, saved["nextFp"].as_str().unwrap());
                set_pin(&server, Some(promoted));
                assert!(ca_announcement(&server).is_ok(), "the new CA alone reaches it");
                // A desktop that slept through the week: the old CA alone no longer does, and it pairs again.
                set_pin(&server, Some(old));
                assert!(ca_announcement(&server).is_err(), "the old CA alone must fail");
                println!("PROMOTED to {}", saved["nextFp"].as_str().unwrap());
            }
            other => panic!("LGR_E2E_PHASE={other:?}"),
        }
    }

    #[test]
    #[ignore]
    fn a_real_master() {
        let server = std::env::var("LGR_TEST_MASTER").expect("LGR_TEST_MASTER");
        let fp = std::env::var("LGR_TEST_MASTER_FP").expect("LGR_TEST_MASTER_FP");
        let ServerKind::Master { fingerprint, ca_pem, .. } = probe(&server).unwrap() else {
            panic!("{server} is not a master")
        };
        assert_eq!(fingerprint, fp);
        assert_eq!(confirm(&server, VECTOR.0), Err("fingerprint_mismatch".into()));
        assert_eq!(confirm(&server, &fp).unwrap().fingerprint, fp);
        // Unpinned, the OS store refuses the master's certificate.
        let health = format!("{server}/api/health");
        assert!(client_for(&server, Duration::from_secs(10)).unwrap().get(&health).send().is_err());
        assert!(set_pin(&server, Some(MasterPin::new(&ca_pem, &fp).unwrap())));
        let res = client_for(&server, Duration::from_secs(10)).unwrap().get(&health).send().unwrap();
        assert!(res.status().is_success(), "{}", res.status());
        // Without a desktop credential the LAN answers 401 (FR-20.32): TLS held, the gate spoke.
        let res = client_for(&server, Duration::from_secs(10)).unwrap().get(format!("{server}/api/auth/me")).send().unwrap();
        assert_eq!(res.status().as_u16(), 401);
        // The socket: TLS through the pin, then the gate refuses an upgrade with a forged token.
        let ws = format!("{}/ws/desktop", server.replacen("https://", "wss://", 1));
        match ws_connect(&ws, "a.b.c") {
            Ok(_) => panic!("the gate let a forged token upgrade"),
            Err(err) => assert!(err.contains("401"), "{err}"),
        }
    }

    /// The whole pairing against a real LGR Server, through every client the shell has: enrollment,
    /// a token, `/self`, the bridge's assignment, presence (authenticated over the pinned socket) and
    /// the bridge's socket. Needs `LGR_TEST_MASTER`, `LGR_TEST_MASTER_FP`, `LGR_TEST_MASTER_CODE`
    /// (minted on its Desktops page) and `LOCALAPPDATA` pointed at a scratch `lgr-desktop-test`
    /// directory. `cargo test -- --ignored a_real_master_pairs`.
    #[test]
    #[ignore]
    fn a_real_master_pairs_end_to_end() {
        // ⚠ Enrolling writes a desktop key under LOCALAPPDATA. On a machine with LGR Desktop
        // installed, the real one would be replaced: refuse unless it points at a scratch directory.
        let scratch = std::env::var("LOCALAPPDATA").unwrap_or_default();
        assert!(scratch.contains("lgr-desktop-test"), "LOCALAPPDATA must be a scratch lgr-desktop-test dir, not {scratch}");
        let server = std::env::var("LGR_TEST_MASTER").expect("LGR_TEST_MASTER");
        let fp = std::env::var("LGR_TEST_MASTER_FP").expect("LGR_TEST_MASTER_FP");
        let code = std::env::var("LGR_TEST_MASTER_CODE").expect("LGR_TEST_MASTER_CODE");
        let version = env!("CARGO_PKG_VERSION");

        assert!(set_pin(&server, Some(confirm(&server, &fp).unwrap())));
        let stored = crate::enroll::enroll(&server, &code, "P1-6B-TEST", version).expect("enrolls through the pin");
        assert!(!stored.desktop_id.is_empty());
        let token = crate::enroll::mint_token(&server).expect("mints a token through the pin");
        crate::enroll::report_self(&server, version, &[], None).expect("PUT /self passes the LAN gate");
        let devices = crate::bridge::fetch_assignment(&server).expect("the assignment passes the LAN gate");
        assert!(devices.is_empty());

        // Presence: the token on the upgrade (the gate), then as the first message (the socket).
        let wss = server.replacen("https://", "wss://", 1);
        let mut socket = ws_connect(&format!("{wss}/ws/desktop"), &token).expect("the presence socket opens");
        if let tungstenite::stream::MaybeTlsStream::Rustls(s) = socket.get_ref() {
            s.get_ref().set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        let auth = serde_json::json!({ "type": "desktop:auth", "token": token }).to_string();
        socket.send(tungstenite::Message::Text(auth)).unwrap();
        loop {
            match socket.read() {
                Ok(tungstenite::Message::Text(t)) if t.contains("desktop:authenticated") => break,
                Ok(tungstenite::Message::Text(t)) => assert!(!t.contains("desktop:error"), "{t}"),
                Ok(_) => {}
                Err(e) => panic!("presence never authenticated: {e}"),
            }
        }
        let _ = socket.close(None);
        // The fiscal bridge's socket upgrades the same way (no device to register here).
        let bridge = ws_connect(&format!("{wss}/ws/fiscal-bridge"), &token).expect("the bridge socket opens");
        drop(bridge);
    }
}
