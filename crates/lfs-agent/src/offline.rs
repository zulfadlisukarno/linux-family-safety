//! What this computer does when it can't reach the hub.
//!
//! The hub sends each child's rule and this computer's secret for parent
//! codes (TOTP). They are kept in a file readable by root only, so they
//! still work while the hub is down:
//!
//! - `code`: the login screen asks for a parent code from an authenticator
//!   app. A right code gives the child's minutes. Each code works once, and
//!   [`MAX_FAILS`] wrong codes in a row stop code entry for [`LOCK_SECS`].
//! - `daily`: the child's minutes once a day on this computer without a
//!   code, then as `code`.
//! - `block`: nobody gets in until the hub is back (time already given still
//!   counts, and `sudo lfs-agent approve` still works).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DEFAULT_PATH: &str = "/var/lib/lfs-agent/offline.json";

/// Wrong codes in a row before code entry stops for a while.
pub const MAX_FAILS: u32 = 5;
/// How long code entry stops after too many wrong codes.
pub const LOCK_SECS: u64 = 5 * 60;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Code,
    Daily,
    Block,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub child: String,
    pub mode: Mode,
    pub minutes: u32,
}

/// As the hub sends it (`GET /api/v1/device/offline`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Base32.
    pub code_secret: String,
    pub children: Vec<Rule>,
}

/// For a child the hub hasn't told us about (yet).
const DEFAULT_RULE: (Mode, u32) = (Mode::Code, 60);

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
struct Data {
    #[serde(default)]
    settings: Option<Settings>,
    /// The newest code time step used; it and older ones are refused.
    #[serde(default)]
    used_step: u64,
    /// The day (local, `YYYY-MM-DD`) each child last had their daily minutes.
    #[serde(default)]
    daily_used: HashMap<String, String>,
    #[serde(default)]
    fails: u32,
    /// Unix time until which code entry is stopped.
    #[serde(default)]
    locked_until: u64,
    /// The latest clock time seen when a daily allowance was given. A clock
    /// behind this was set back, so no daily allowance is given then.
    #[serde(default)]
    latest_seen: u64,
}

/// How far behind `latest_seen` the clock may be before it counts as set back.
const CLOCK_SLACK: u64 = 5 * 60;

/// What to do for a child at login while the hub is out of reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Never heard from the hub: a parent approves on this computer.
    WaitHere,
    Block,
    /// Ask for a parent code, which gives `minutes`.
    Code {
        minutes: u32,
    },
    /// Today's minutes, given now.
    Daily {
        minutes: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeError {
    Wrong,
    /// Too many wrong codes: try again in this many seconds.
    Locked(u64),
}

pub struct Offline {
    path: Option<PathBuf>,
    data: Mutex<Data>,
}

impl Offline {
    /// Load the saved settings. `None` keeps everything in memory (tests).
    pub fn load(path: Option<PathBuf>) -> Self {
        let data = match &path {
            Some(p) => match fs::read(p) {
                Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                    eprintln!("ignoring {}: {e}", p.display());
                    Data::default()
                }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Data::default(),
                Err(e) => {
                    eprintln!("cannot read {}: {e}", p.display());
                    Data::default()
                }
            },
            None => Data::default(),
        };
        Self {
            path,
            data: Mutex::new(data),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn save(&self, d: &Data) {
        let Some(path) = &self.path else { return };
        if let Err(e) = write_private(path, d) {
            eprintln!("cannot save {}: {e}", path.display());
        }
    }

    /// Take the latest settings from the hub.
    pub fn update(&self, s: Settings) {
        let mut d = self.lock();
        if d.settings.as_ref() == Some(&s) {
            return;
        }
        if d.settings.as_ref().map(|o| &o.code_secret) != Some(&s.code_secret) {
            // A new secret: steps used with the old one mean nothing now.
            d.used_step = 0;
            d.fails = 0;
            d.locked_until = 0;
            if d.settings.is_some() {
                eprintln!("got a new secret for parent codes from the hub");
            }
        }
        d.settings = Some(s);
        self.save(&d);
    }

    /// Decide what to do for `user`, who is logging in while the hub is out
    /// of reach. `today` is the local date and `unix` the clock's time; a
    /// daily allowance is used up here.
    pub fn plan(&self, user: &str, today: &str, unix: u64) -> Plan {
        let mut d = self.lock();
        let Some(s) = &d.settings else {
            return Plan::WaitHere;
        };
        let (mode, minutes) = s
            .children
            .iter()
            .find(|r| r.child == user)
            .map(|r| (r.mode, r.minutes.clamp(1, lfs_proto::MAX_GRANT_MIN)))
            .unwrap_or(DEFAULT_RULE);
        match mode {
            Mode::Block => Plan::Block,
            Mode::Code => Plan::Code { minutes },
            Mode::Daily if d.daily_used.get(user).map(String::as_str) == Some(today) => {
                Plan::Code { minutes }
            }
            Mode::Daily if unix + CLOCK_SLACK < d.latest_seen => {
                eprintln!("the clock was set back: asking for a parent code instead");
                Plan::Code { minutes }
            }
            Mode::Daily => {
                d.daily_used.insert(user.to_owned(), today.to_owned());
                d.latest_seen = d.latest_seen.max(unix);
                self.save(&d);
                Plan::Daily { minutes }
            }
        }
    }

    /// Seconds until code entry works again, if it is stopped.
    pub fn locked_for(&self, unix: u64) -> Option<u64> {
        let d = self.lock();
        (unix < d.locked_until).then(|| d.locked_until - unix)
    }

    /// Check a parent code typed at `unix` time. A right code can't be used again.
    pub fn check_code(&self, typed: &str, unix: u64) -> Result<(), CodeError> {
        let mut d = self.lock();
        if unix < d.locked_until {
            return Err(CodeError::Locked(d.locked_until - unix));
        }
        let secret = d
            .settings
            .as_ref()
            .and_then(|s| lfs_net::totp::from_base32(&s.code_secret));
        let step = secret.and_then(|s| lfs_net::totp::verify(&s, typed, unix, d.used_step));
        let r = match step {
            Some(step) => {
                d.used_step = step;
                d.fails = 0;
                Ok(())
            }
            None => {
                d.fails += 1;
                if d.fails >= MAX_FAILS {
                    d.fails = 0;
                    d.locked_until = unix + LOCK_SECS;
                    Err(CodeError::Locked(LOCK_SECS))
                } else {
                    Err(CodeError::Wrong)
                }
            }
        };
        self.save(&d);
        r
    }
}

/// Forget the hub's settings, when this computer is paired again or unpaired.
pub fn forget(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("cannot remove {}: {e}", path.display()),
    }
}

fn write_private(path: &Path, d: &Data) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(d).map_err(io::Error::other)?)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

/// Today's date on this computer's clock and time zone, as `YYYY-MM-DD`.
pub fn today() -> String {
    use nix::libc;
    let t: libc::time_t = unix_now() as libc::time_t;
    // SAFETY: localtime_r writes only into `tm`, which we own.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        return String::new();
    }
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How long code entry is stopped, for the login screen.
pub fn wait_text(secs: u64) -> String {
    match secs.div_ceil(60) {
        0 | 1 => "1 minute".into(),
        m => format!("{m} minutes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lfs_net::totp;

    const SECRET: &[u8] = b"12345678901234567890";
    const T: u64 = 1_765_500_000;

    fn settings(rules: Vec<Rule>) -> Settings {
        Settings {
            code_secret: totp::to_base32(SECRET),
            children: rules,
        }
    }

    fn code(t: u64) -> String {
        totp::format_code(totp::code_at(SECRET, totp::step(t)))
    }

    #[test]
    fn no_settings_waits_here() {
        let o = Offline::load(None);
        assert_eq!(o.plan("kid", "2026-12-12", T), Plan::WaitHere);
        assert_eq!(o.check_code(&code(T), T), Err(CodeError::Wrong));
    }

    #[test]
    fn rules_per_child() {
        let o = Offline::load(None);
        o.update(settings(vec![
            Rule {
                child: "a".into(),
                mode: Mode::Block,
                minutes: 60,
            },
            Rule {
                child: "b".into(),
                mode: Mode::Daily,
                minutes: 45,
            },
            Rule {
                child: "c".into(),
                mode: Mode::Code,
                minutes: 30,
            },
        ]));
        assert_eq!(o.plan("a", "2026-12-12", T), Plan::Block);
        assert_eq!(o.plan("b", "2026-12-12", T), Plan::Daily { minutes: 45 });
        assert_eq!(o.plan("b", "2026-12-12", T), Plan::Code { minutes: 45 });
        assert_eq!(o.plan("b", "2026-12-13", T), Plan::Daily { minutes: 45 });
        assert_eq!(o.plan("c", "2026-12-12", T), Plan::Code { minutes: 30 });
        assert_eq!(o.plan("new", "2026-12-12", T), Plan::Code { minutes: 60 });
        // Clock set back a day after a daily allowance: no second one.
        assert_eq!(
            o.plan("b", "2026-12-11", T - 86_400),
            Plan::Code { minutes: 45 }
        );
    }

    #[test]
    fn codes_work_once() {
        let o = Offline::load(None);
        o.update(settings(vec![]));
        assert_eq!(o.check_code(&code(T), T), Ok(()));
        assert_eq!(o.check_code(&code(T), T + 5), Err(CodeError::Wrong));
        // An older code is refused too, once a newer one was used.
        assert_eq!(o.check_code(&code(T - 30), T), Err(CodeError::Wrong));
        assert_eq!(o.check_code(&code(T + 30), T + 30), Ok(()));
    }

    #[test]
    fn too_many_wrong_codes_stop_entry() {
        let o = Offline::load(None);
        o.update(settings(vec![]));
        for _ in 1..MAX_FAILS {
            assert_eq!(o.check_code("000000", T), Err(CodeError::Wrong));
        }
        assert_eq!(o.check_code("000000", T), Err(CodeError::Locked(LOCK_SECS)));
        assert_eq!(o.locked_for(T + 10), Some(LOCK_SECS - 10));
        // Even a right code is refused while stopped.
        assert_eq!(
            o.check_code(&code(T + 60), T + 60),
            Err(CodeError::Locked(LOCK_SECS - 60))
        );
        let later = T + LOCK_SECS;
        assert_eq!(o.locked_for(later), None);
        assert_eq!(o.check_code(&code(later), later), Ok(()));
    }

    #[test]
    fn new_secret_resets_and_is_saved() {
        let dir = std::env::temp_dir().join(format!("lfs-offline-{}", std::process::id()));
        let path = dir.join("offline.json");
        let o = Offline::load(Some(path.clone()));
        o.update(settings(vec![]));
        assert_eq!(o.check_code(&code(T), T), Ok(()));
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Kept across restarts: the used code stays used.
        let o = Offline::load(Some(path.clone()));
        assert_eq!(o.check_code(&code(T), T), Err(CodeError::Wrong));
        // A new secret from the hub: old codes stop working.
        o.update(Settings {
            code_secret: totp::to_base32(b"another secret 12345"),
            children: vec![],
        });
        assert_eq!(o.check_code(&code(T + 30), T + 30), Err(CodeError::Wrong));
        forget(&path);
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dates_and_texts() {
        let d = today();
        assert_eq!(d.len(), 10, "{d}");
        assert_eq!(wait_text(10), "1 minute");
        assert_eq!(wait_text(300), "5 minutes");
    }
}
