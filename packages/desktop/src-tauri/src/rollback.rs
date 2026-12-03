//! lgr#999 — a crash-looping update goes back to its last known good version, by re-running that
//! version's own installer, kept on this machine for the purpose.
//!
//! The mechanism, as agreed on the issue:
//!  · Before installing Y, the running version X's installer and its `.sig` are kept here, beside
//!    `update-state.json`. Normally they were kept when X itself was installed (X was the candidate
//!    then). Where X was installed by hand, both are fetched by version from the hub and verified
//!    before they are kept. If X's installer cannot be kept, the update still goes ahead, and the
//!    hub is told that no rollback was kept: never worse than before.
//!  · Y's verified bytes and `.sig` are kept too, as the candidate. Y becomes the kept last good
//!    only once it reaches `shell_ready` (`Kept::settle`).
//!  · On Y's third start in a row without the UI (`update::UpdateState::on_start`), X's kept
//!    installer is re-verified exactly as an update is, and run silently as the per-user installer.
//!    Never elevated. Y is remembered as refused.
//!
//! This file is the store and the policies over it, written against a `Verify` the tests fake. The
//! checks themselves are `install.rs`'s (`install::Pinned`), and the decisions are `update.rs`'s.

use std::path::{Path, PathBuf};

use crate::update::{parse_version, same_version, KeptError};

/// The app's identifier (`tauri.conf.json`), which the single-instance plugin names its mutex after.
pub const APP_IDENTIFIER: &str = "com.lgr.desktop";

/// How the kept installer is run: silent (`/S`, the agreed mechanism's "run it silently"), as an
/// update over the installed app (`/UPDATE`, as the updater plugin runs every update), and starting
/// the app again once it is installed (`/R`).
///
/// ⚠ The Tauri NSIS template these flags belong to (tauri-bundler 2.8.1, pinned by tauri-cli
/// 2.10.1): with `/S` no page is shown, so nothing asks whether to downgrade; the silent-downgrade
/// abort is compiled in only when `allowDowngrades` is false, and it defaults to true; a running
/// `lgr-desktop.exe` of this user is closed without asking; and `/R` restarts the app through
/// `RunAsUser` once the install succeeded.
pub const INSTALLER_ARGS: [&str; 3] = ["/S", "/UPDATE", "/R"];

/// Which kept installer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The last version that reached the UI here: what a crash loop goes back to.
    LastGood,
    /// The version being installed, until it reaches the UI.
    Candidate,
}

impl Role {
    fn prefix(self) -> &'static str {
        match self {
            Role::LastGood => "last-good",
            Role::Candidate => "candidate",
        }
    }
}

/// One kept installer and its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptInstaller {
    pub version: String,
    pub installer: PathBuf,
    pub signature: PathBuf,
}

/// What `Kept::settle` did at `shell_ready`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    Nothing,
    /// The candidate reached the UI and is the last good installer now.
    Promoted(String),
    /// A candidate of another version: refused by a rollback, or its install never took.
    Discarded(String),
    Failed(String),
}

/// The kept installers, in the shell's local folder: `last-good_<v><tail>` and
/// `candidate_<v><tail>`, each with its `.sig`.
///
/// ⚠ The names are ours, not the release's: what binds an installer to its version is the signed
/// `file:` in its `.sig` (`install::verify_minisign`), never a file name, which anyone could change.
pub struct Kept {
    dir: PathBuf,
    /// What follows the version in a release file's name on this platform (`install::artifact_tail`).
    tail: &'static str,
}

impl Kept {
    pub fn new(dir: PathBuf, tail: &'static str) -> Self {
        Self { dir, tail }
    }

    fn file_name(&self, role: Role, version: &str) -> String {
        format!("{}_{version}{}", role.prefix(), self.tail)
    }

    /// The version a file of `role` is kept for, when the name is one of ours.
    fn version_of(&self, role: Role, name: &str) -> Option<String> {
        let v = name.strip_prefix(role.prefix())?.strip_prefix('_')?.strip_suffix(self.tail)?;
        parse_version(v).is_some().then(|| v.to_string())
    }

    /// Every file of `role` here: installers, signatures, and what a torn write left behind.
    fn files_of(&self, role: Role) -> Vec<PathBuf> {
        let prefix = format!("{}_", role.prefix());
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix)))
            .collect()
    }

    /// The installer kept as `role`, with its signature beside it.
    ///
    /// ⚠ One without the other is not kept: a crash between the two writes must not leave an
    /// installer that looks ready to run.
    pub fn find(&self, role: Role) -> Option<KeptInstaller> {
        let mut found: Vec<(KeptInstaller, (crate::update::SemVer, String))> = self
            .files_of(role)
            .into_iter()
            .filter(|p| p.is_file())
            .filter_map(|installer| {
                let name = installer.file_name()?.to_str()?.to_string();
                let version = self.version_of(role, &name)?;
                let parsed = parse_version(&version)?;
                let signature = installer.with_file_name(format!("{name}.sig"));
                signature.is_file().then_some((KeptInstaller { version, installer, signature }, parsed))
            })
            .collect();
        // Only ever one. Should a crash have left two, the newest is the one that was meant.
        found.sort_by(|a, b| crate::update::compare(&b.1, &a.1));
        found.into_iter().next().map(|(k, _)| k)
    }

    /// Keep `bytes` and `signature` as `role` for `version`, in place of whatever was kept there.
    ///
    /// ⚠ Each file is written whole, through a temporary name, and only then do the old ones go:
    /// a failure part-way keeps what was there before.
    pub fn store(&self, role: Role, version: &str, bytes: &[u8], signature: &str) -> Result<KeptInstaller, String> {
        if parse_version(version).is_none() {
            return Err(format!("not a version: {version:?}"));
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot create {}: {e}", self.dir.display()))?;
        let name = self.file_name(role, version);
        let installer = self.dir.join(&name);
        let sig = self.dir.join(format!("{name}.sig"));
        write_whole(&installer, bytes)?;
        write_whole(&sig, signature.as_bytes())?;
        for p in self.files_of(role) {
            if p != installer && p != sig {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(KeptInstaller { version: version.to_string(), installer, signature: sig })
    }

    /// Forget everything kept as `role`.
    pub fn discard(&self, role: Role) {
        for p in self.files_of(role) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// `shell_ready`: the candidate the running version was installed from becomes the kept last
    /// good installer. A candidate of any other version goes (a rollback refused it, or its install
    /// never took), and so does anything a torn write left behind.
    pub fn settle(&self, running: &str) -> Settled {
        let Some(c) = self.find(Role::Candidate) else {
            self.discard(Role::Candidate);
            return Settled::Nothing;
        };
        if !same_version(&c.version, running) {
            self.discard(Role::Candidate);
            return Settled::Discarded(c.version);
        }
        let name = self.file_name(Role::LastGood, &c.version);
        let installer = self.dir.join(&name);
        let signature = self.dir.join(format!("{name}.sig"));
        // The signature first: a last-good installer is only ever found with one beside it.
        if let Err(e) = std::fs::rename(&c.signature, &signature).and_then(|()| std::fs::rename(&c.installer, &installer)) {
            return Settled::Failed(e.to_string());
        }
        for p in self.files_of(Role::LastGood) {
            if p != installer && p != signature {
                let _ = std::fs::remove_file(p);
            }
        }
        self.discard(Role::Candidate);
        Settled::Promoted(c.version)
    }
}

fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("cannot write {}: {e}", path.display())
        })
}

/// The checks a kept installer is held to. A trait so the policies below are tested with fakes;
/// the one that runs is `install::Pinned`, the checks an update makes.
pub trait Verify {
    /// minisign against the key compiled into this binary, bound to `version` by the signed file
    /// name. In-process and cheap.
    fn signed(&self, bytes: &[u8], signature: &str, version: &str) -> Result<(), String>;
    /// Every check an update makes, on bytes about to be kept: minisign with the version binding,
    /// and the platform's own signature (Authenticode with the exact publisher CN).
    fn bytes(&self, bytes: &[u8], signature: &str, version: &str) -> Result<String, String>;
    /// The same checks, on the very file about to be run.
    fn file(&self, path: &Path, signature: &str, version: &str) -> Result<String, String>;
}

/// Why the last good version's installer could not be kept for an update. `reason` is what the
/// hub is told (`RecoveryKind::NoRollbackKept`); `detail` is for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotKept {
    pub reason: &'static str,
    pub detail: String,
}

impl NotKept {
    pub fn new(reason: &'static str, detail: impl Into<String>) -> Self {
        Self { reason, detail: detail.into() }
    }
}

/// The reasons a `NotKept` gives.
pub mod not_kept {
    /// There is no last good version to keep an installer of.
    pub const NO_VERSION: &str = "no_version";
    /// The hub does not serve it: not a published release there, or a master, which serves only
    /// the release it keeps.
    pub const NOT_SERVED: &str = "not_served";
    pub const FETCH_FAILED: &str = "fetch_failed";
    /// It failed a check an update makes.
    pub const INVALID: &str = "invalid";
    pub const CANNOT_STORE: &str = "cannot_store";
}

/// How a fetch of a release file from the hub failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The hub answered, and not with the file.
    NotServed(String),
    /// It could not be asked, or the answer did not arrive whole.
    Failed(String),
}

/// Before installing an update: make sure the installer of `fallback`, the version to go back to,
/// is kept and still proves what it is. Fetched from the hub (`fetch`) only when it is not, and
/// verified with every check an update makes BEFORE it is kept.
///
/// ⚠ A kept installer of any other version, or one that no longer verifies, is dropped: the
/// rollback goes back to `fallback` or nowhere.
pub fn ensure_last_good(
    kept: &Kept,
    fallback: &str,
    verify: &dyn Verify,
    fetch: impl FnOnce() -> Result<(Vec<u8>, String), FetchError>,
) -> Result<KeptInstaller, NotKept> {
    if parse_version(fallback).is_none() {
        return Err(NotKept::new(not_kept::NO_VERSION, format!("no last good version ({fallback:?})")));
    }
    if let Some(k) = kept.find(Role::LastGood) {
        let proves = same_version(&k.version, fallback)
            && std::fs::read(&k.installer)
                .ok()
                .zip(std::fs::read_to_string(&k.signature).ok())
                .is_some_and(|(bytes, sig)| verify.signed(&bytes, &sig, &k.version).is_ok());
        if proves {
            return Ok(k);
        }
        kept.discard(Role::LastGood);
    }
    let (bytes, signature) = fetch().map_err(|e| match e {
        FetchError::NotServed(d) => NotKept::new(not_kept::NOT_SERVED, d),
        FetchError::Failed(d) => NotKept::new(not_kept::FETCH_FAILED, d),
    })?;
    verify.bytes(&bytes, &signature, fallback).map_err(|e| NotKept::new(not_kept::INVALID, e))?;
    kept.store(Role::LastGood, fallback, &bytes, &signature).map_err(|e| NotKept::new(not_kept::CANNOT_STORE, e))
}

/// At the crash loop's limit: the kept installer of `fallback`, re-verified exactly as an update is,
/// on the very file that is about to be run.
pub fn verified_for_rollback(kept: &Kept, fallback: &str, verify: &dyn Verify) -> Result<KeptInstaller, KeptError> {
    let k = kept
        .find(Role::LastGood)
        .filter(|k| same_version(&k.version, fallback))
        .ok_or(KeptError::Missing)?;
    let signature = std::fs::read_to_string(&k.signature).map_err(|_| KeptError::Missing)?;
    verify.file(&k.installer, &signature, &k.version).map_err(KeptError::Invalid)?;
    Ok(k)
}

/// Where the hub serves the installer of `fallback`: `/api/desktop/download/<version>/<file>` on the
/// server this desktop is registered with (`release-download.ts`, published releases only), the file
/// named as the release names it. The name is read off the offered update's own address
/// (`offered_url`, the manifest's), so a release that renames its files is followed, not guessed.
pub fn fallback_installer_url(server_url: &str, offered_url: &str, offered: &str, fallback: &str, tail: &str) -> Option<String> {
    parse_version(fallback)?;
    let file = offered_url.split(['?', '#']).next()?.rsplit('/').next()?;
    let prefix = file.strip_suffix(&format!("_{offered}{tail}"))?;
    if prefix.is_empty() {
        return None;
    }
    Some(format!("{}/api/desktop/download/{fallback}/{prefix}_{fallback}{tail}", server_url.trim_end_matches('/')))
}

/// Run the kept installer, the way `INSTALLER_ARGS` says. The caller exits for it.
///
/// ⚠ **Never elevated.** `CreateProcess`, which `Command` uses, never shows a UAC prompt: an
/// executable that asks for administrator rights fails with ERROR_ELEVATION_REQUIRED instead.
/// (`ShellExecute`, which the updater plugin uses, would prompt.) The per-user NSIS installer asks
/// for none (`RequestExecutionLevel user`), and there is no per-machine path here at all.
pub fn run_installer(installer: &Path) -> Result<u32, String> {
    std::process::Command::new(installer)
        .args(INSTALLER_ARGS)
        .spawn()
        .map(|child| child.id())
        .map_err(|e| format!("installer_not_started: {e}"))
}

/// Is another LGR Desktop running in this session already? Then this launch is a second instance,
/// which hands its arguments over and exits in the single-instance plugin's setup: no start of
/// this version at all, and never one to count (lgr#999).
///
/// ⚠ The guard runs before the plugin, so it asks for the plugin's own mutex by name.
#[cfg(windows)]
pub fn another_instance_running() -> bool {
    named_mutex_exists(&format!("{APP_IDENTIFIER}-sim"))
}

/// Elsewhere a crash loop only reports, and a second launch of a Mac app activates the running
/// one rather than starting a process.
#[cfg(not(windows))]
pub fn another_instance_running() -> bool {
    false
}

#[cfg(windows)]
fn named_mutex_exists(name: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call; a handle we get is closed at once.
    let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide.as_ptr()) };
    if handle.is_null() {
        // There, but not ours to open, is still there.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    unsafe { CloseHandle(handle) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for minisign: a signature is `<version>:<checksum of the bytes>`.
    fn sign(bytes: &[u8], version: &str) -> String {
        format!("{version}:{}", checksum(bytes))
    }

    fn checksum(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h: u64, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
    }

    /// The checks, faked: `signed` is the fake minisign above, and `platform_ok` the Authenticode
    /// verdict.
    struct Fake {
        platform_ok: bool,
    }

    impl Verify for Fake {
        fn signed(&self, bytes: &[u8], signature: &str, version: &str) -> Result<(), String> {
            let (v, sum) = signature.split_once(':').ok_or("signature_unreadable")?;
            if sum != checksum(bytes).to_string() {
                return Err("minisign_invalid".into());
            }
            if !same_version(v, version) {
                return Err("signed_for_another_version".into());
            }
            Ok(())
        }
        fn bytes(&self, bytes: &[u8], signature: &str, version: &str) -> Result<String, String> {
            self.signed(bytes, signature, version)?;
            if self.platform_ok {
                Ok("Authenticode CN=test".into())
            } else {
                Err("authenticode_untrusted: status=NotSigned".into())
            }
        }
        fn file(&self, path: &Path, signature: &str, version: &str) -> Result<String, String> {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            self.bytes(&bytes, signature, version)
        }
    }

    const GOOD: Fake = Fake { platform_ok: true };
    const TAIL: &str = "_x64-setup.exe";
    const X: &[u8] = b"the installer of 1.0.0";
    const Y: &[u8] = b"the installer of 1.1.0";

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lgr-999-{name}-{}-{}", std::process::id(), crate::update::now_unix()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    fn never_fetched() -> Result<(Vec<u8>, String), FetchError> {
        panic!("nothing should be fetched")
    }

    #[test]
    fn an_installer_is_kept_only_with_its_signature_beside_it() {
        let dir = scratch("pair");
        let kept = Kept::new(dir.clone(), TAIL);
        assert_eq!(kept.find(Role::LastGood), None);
        let k = kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        assert_eq!(kept.find(Role::LastGood), Some(k.clone()));
        assert_eq!(names(&dir), ["last-good_1.0.0_x64-setup.exe", "last-good_1.0.0_x64-setup.exe.sig"]);
        assert_eq!(kept.find(Role::Candidate), None, "the roles do not mix");

        // ⚠ A torn keep: the installer without its signature is not an installer to run.
        std::fs::remove_file(&k.signature).unwrap();
        assert_eq!(kept.find(Role::LastGood), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeping_again_replaces_what_was_kept_in_that_role_only() {
        let dir = scratch("replace");
        let kept = Kept::new(dir.clone(), TAIL);
        kept.store(Role::LastGood, "0.9.0", b"old", &sign(b"old", "0.9.0")).unwrap();
        kept.store(Role::Candidate, "1.1.0", Y, &sign(Y, "1.1.0")).unwrap();
        kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        assert_eq!(
            names(&dir),
            [
                "candidate_1.1.0_x64-setup.exe",
                "candidate_1.1.0_x64-setup.exe.sig",
                "last-good_1.0.0_x64-setup.exe",
                "last-good_1.0.0_x64-setup.exe.sig",
            ]
        );
        assert!(kept.store(Role::LastGood, "1.0", X, "x").is_err(), "not a version, not kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_that_are_not_ours_are_never_found_and_never_removed() {
        let dir = scratch("foreign");
        for f in ["update-state.json", "settings.json", "last-good_latest_x64-setup.exe", "last-good_1.0.0_x64.msi"] {
            std::fs::write(dir.join(f), b"x").unwrap();
            std::fs::write(dir.join(format!("{f}.sig")), b"x").unwrap();
        }
        let kept = Kept::new(dir.clone(), TAIL);
        assert_eq!(kept.find(Role::LastGood), None);
        kept.store(Role::Candidate, "1.1.0", Y, &sign(Y, "1.1.0")).unwrap();
        assert!(dir.join("update-state.json").exists() && dir.join("settings.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_candidate_that_reached_the_ui_becomes_the_last_good_one() {
        let dir = scratch("promote");
        let kept = Kept::new(dir.clone(), TAIL);
        kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        kept.store(Role::Candidate, "1.1.0", Y, &sign(Y, "1.1.0")).unwrap();
        assert_eq!(kept.settle("1.1.0"), Settled::Promoted("1.1.0".into()));
        let k = kept.find(Role::LastGood).unwrap();
        assert_eq!(k.version, "1.1.0");
        assert_eq!(std::fs::read(&k.installer).unwrap(), Y);
        assert_eq!(names(&dir), ["last-good_1.1.0_x64-setup.exe", "last-good_1.1.0_x64-setup.exe.sig"]);
        assert_eq!(kept.settle("1.1.0"), Settled::Nothing, "settled once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_candidate_of_another_version_is_dropped_and_the_last_good_one_stays() {
        // A rollback put 1.0.0 back: the refused 1.1.0's bytes have no further use.
        let dir = scratch("discard");
        let kept = Kept::new(dir.clone(), TAIL);
        kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        kept.store(Role::Candidate, "1.1.0", Y, &sign(Y, "1.1.0")).unwrap();
        std::fs::write(dir.join("candidate_1.1.0_x64-setup.exe.part"), b"torn").unwrap();
        assert_eq!(kept.settle("1.0.0"), Settled::Discarded("1.1.0".into()));
        assert_eq!(names(&dir), ["last-good_1.0.0_x64-setup.exe", "last-good_1.0.0_x64-setup.exe.sig"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_kept_already_is_kept_when_it_still_proves_what_it_is() {
        let dir = scratch("still");
        let kept = Kept::new(dir.clone(), TAIL);
        kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        let k = ensure_last_good(&kept, "1.0.0", &GOOD, never_fetched).unwrap();
        assert_eq!(k.version, "1.0.0");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_installer_is_fetched_and_verified_before_it_is_kept() {
        // The running version was installed by hand, so nothing was kept when it was installed.
        let dir = scratch("fetch");
        let kept = Kept::new(dir.clone(), TAIL);
        let mut asked = false;
        let k = ensure_last_good(&kept, "1.0.0", &GOOD, || {
            asked = true;
            Ok((X.to_vec(), sign(X, "1.0.0")))
        })
        .unwrap();
        assert!(asked);
        assert_eq!((k.version.as_str(), std::fs::read(&k.installer).unwrap()), ("1.0.0", X.to_vec()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fetched_installer_that_fails_a_check_is_never_kept() {
        let dir = scratch("bad-fetch");
        let kept = Kept::new(dir.clone(), TAIL);
        let tampered = ensure_last_good(&kept, "1.0.0", &GOOD, || Ok((b"tampered".to_vec(), sign(X, "1.0.0"))));
        assert_eq!(tampered.unwrap_err().reason, not_kept::INVALID);
        // ⚠ A genuine installer of ANOTHER version is the downgrade attack: refused too.
        let other = ensure_last_good(&kept, "1.0.0", &GOOD, || Ok((Y.to_vec(), sign(Y, "1.1.0"))));
        assert_eq!(other.unwrap_err().reason, not_kept::INVALID);
        // And one whose Authenticode is not roomler's.
        let unsigned = ensure_last_good(&kept, "1.0.0", &Fake { platform_ok: false }, || Ok((X.to_vec(), sign(X, "1.0.0"))));
        assert_eq!(unsigned.unwrap_err().reason, not_kept::INVALID);
        assert_eq!(names(&dir), Vec::<String>::new(), "nothing was kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hub_that_does_not_serve_it_means_no_rollback_kept() {
        let dir = scratch("not-served");
        let kept = Kept::new(dir.clone(), TAIL);
        // A stale installer of an older version is no way back to 1.0.0.
        kept.store(Role::LastGood, "0.9.0", b"old", &sign(b"old", "0.9.0")).unwrap();
        let e = ensure_last_good(&kept, "1.0.0", &GOOD, || Err(FetchError::NotServed("HTTP 404".into()))).unwrap_err();
        assert_eq!((e.reason, e.detail.as_str()), (not_kept::NOT_SERVED, "HTTP 404"));
        assert_eq!(names(&dir), Vec::<String>::new());
        let e = ensure_last_good(&kept, "1.0.0", &GOOD, || Err(FetchError::Failed("timed out".into()))).unwrap_err();
        assert_eq!(e.reason, not_kept::FETCH_FAILED);
        let e = ensure_last_good(&kept, "", &GOOD, never_fetched).unwrap_err();
        assert_eq!(e.reason, not_kept::NO_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_installer_that_no_longer_proves_itself_is_fetched_again() {
        let dir = scratch("stale");
        let kept = Kept::new(dir.clone(), TAIL);
        // Kept under 1.0.0's name, but signed for 1.1.0: whatever it is, it is not 1.0.0's.
        kept.store(Role::LastGood, "1.0.0", Y, &sign(Y, "1.1.0")).unwrap();
        let k = ensure_last_good(&kept, "1.0.0", &GOOD, || Ok((X.to_vec(), sign(X, "1.0.0")))).unwrap();
        assert_eq!(std::fs::read(&k.installer).unwrap(), X);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_rollback_runs_only_an_installer_that_passes_every_check() {
        let dir = scratch("rollback");
        let kept = Kept::new(dir.clone(), TAIL);
        assert_eq!(verified_for_rollback(&kept, "1.0.0", &GOOD), Err(KeptError::Missing));

        kept.store(Role::LastGood, "0.9.0", b"old", &sign(b"old", "0.9.0")).unwrap();
        assert_eq!(verified_for_rollback(&kept, "1.0.0", &GOOD), Err(KeptError::Missing), "another version's is no way back");

        let k = kept.store(Role::LastGood, "1.0.0", X, &sign(X, "1.0.0")).unwrap();
        assert_eq!(verified_for_rollback(&kept, "1.0.0", &GOOD), Ok(k.clone()));
        assert!(matches!(
            verified_for_rollback(&kept, "1.0.0", &Fake { platform_ok: false }),
            Err(KeptError::Invalid(e)) if e.starts_with("authenticode_untrusted")
        ));

        // ⚠ Changed on disk since it was kept: the check is of the file that would run.
        std::fs::write(&k.installer, b"replaced").unwrap();
        assert_eq!(verified_for_rollback(&kept, "1.0.0", &GOOD), Err(KeptError::Invalid("minisign_invalid".into())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_good_installer_is_asked_for_under_the_releases_own_name() {
        let offered = "https://hub.example/api/desktop/download/1.1.0/LGR.Desktop_1.1.0_x64-setup.exe";
        assert_eq!(
            fallback_installer_url("https://hub.example/", offered, "1.1.0", "1.0.0", TAIL).as_deref(),
            Some("https://hub.example/api/desktop/download/1.0.0/LGR.Desktop_1.0.0_x64-setup.exe")
        );
        // A name the hub encoded is passed on as it was.
        let encoded = "https://hub.example/api/desktop/download/1.1.0/LGR%20Desktop_1.1.0_x64-setup.exe?x=1";
        assert_eq!(
            fallback_installer_url("https://lan.example:8443", encoded, "1.1.0", "1.0.0", TAIL).as_deref(),
            Some("https://lan.example:8443/api/desktop/download/1.0.0/LGR%20Desktop_1.0.0_x64-setup.exe")
        );
        // Anything that is not the offered version's installer is no name to go by.
        assert_eq!(fallback_installer_url("https://hub.example", offered, "1.1.1", "1.0.0", TAIL), None);
        assert_eq!(fallback_installer_url("https://hub.example", offered, "1.1.0", "", TAIL), None);
        assert_eq!(fallback_installer_url("https://hub.example", "https://hub.example/_1.1.0_x64-setup.exe", "1.1.0", "1.0.0", TAIL), None);
    }

    #[test]
    fn the_kept_installer_is_run_silently_as_an_update() {
        // What the updater plugin passes the NSIS installer (`updater.rs`), with `/S` for silent.
        assert_eq!(INSTALLER_ARGS, ["/S", "/UPDATE", "/R"]);
        // A file that is not there is an error to report, never a panic in the start guard.
        let missing = std::env::temp_dir().join("lgr-999-no-such-installer.exe");
        assert!(run_installer(&missing).unwrap_err().starts_with("installer_not_started"));
    }

    #[test]
    fn the_single_instance_mutex_is_named_after_the_apps_identifier() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"].as_str(), Some(APP_IDENTIFIER));
    }

    #[cfg(windows)]
    #[test]
    fn a_named_mutex_is_seen_while_it_exists() {
        use windows_sys::Win32::Foundation::CloseHandle;
        // Declared here rather than through windows-sys, whose binding needs its `Win32_Security`
        // feature for the attributes pointer: the plugin's own call passes null, as this does.
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(attributes: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> *mut core::ffi::c_void;
        }
        let name = format!("lgr-999-test-{}-{}", std::process::id(), crate::update::now_unix());
        assert!(!named_mutex_exists(&name));
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        assert!(!handle.is_null());
        assert!(named_mutex_exists(&name));
        unsafe { CloseHandle(handle) };
        assert!(!named_mutex_exists(&name));
    }
}
