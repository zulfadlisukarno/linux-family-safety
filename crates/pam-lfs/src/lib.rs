//! `pam_lfs.so`: holds a managed child's login until a parent approves.
//!
//! Add it to the **account** stack, after the password has been checked:
//!
//! ```text
//! account required pam_lfs.so
//! ```
//!
//! Module arguments (all optional):
//!
//! | argument            | default                | meaning                                        |
//! |---------------------|------------------------|------------------------------------------------|
//! | `socket=PATH`       | `/run/lfs/agent.sock`  | agent socket                                   |
//! | `group=NAME`        | `lfs-children`         | members of this group are managed children     |
//! | `timeout=SECONDS`   | `270`                  | give up waiting for a parent after this long   |
//! | `refresh=SECONDS`   | `30`                   | repeat the "still waiting" message this often  |
//! | `fail_open`         | off                    | let children in if the agent is not running    |
//! | `debug`             | off                    | extra messages in the system log               |
//!
//! Users outside the group are never affected: the module returns
//! `PAM_IGNORE` for them without contacting the agent.

use lfs_proto::{read_line, write_line, Reply, Request};
use pamsm::{
    pam_module, LogLvl, Pam, PamError, PamFlags, PamLibExt, PamMsgStyle, PamServiceModule,
};
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub socket: String,
    pub group: String,
    pub timeout: Duration,
    pub refresh: Duration,
    pub fail_open: bool,
    pub debug: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            socket: lfs_proto::DEFAULT_SOCKET.into(),
            group: lfs_proto::DEFAULT_CHILD_GROUP.into(),
            // The GNOME login screen gives up after 5 minutes (the greeter's idle
            // delay), so stop first and tell the child why.
            timeout: Duration::from_secs(270),
            refresh: Duration::from_secs(30),
            fail_open: false,
            debug: false,
        }
    }
}

impl Config {
    /// Parse PAM module arguments. Unknown arguments are returned so they can be logged.
    pub fn from_args(args: &[String]) -> (Self, Vec<String>) {
        let mut c = Config::default();
        let mut unknown = Vec::new();
        for a in args {
            let secs = |v: &str| {
                v.parse::<u64>()
                    .ok()
                    .filter(|s| *s > 0)
                    .map(Duration::from_secs)
            };
            match a.split_once('=') {
                Some(("socket", v)) if !v.is_empty() => c.socket = v.into(),
                Some(("group", v)) if !v.is_empty() => c.group = v.into(),
                Some(("timeout", v)) if secs(v).is_some() => c.timeout = secs(v).unwrap(),
                Some(("refresh", v)) if secs(v).is_some() => c.refresh = secs(v).unwrap(),
                None if a == "fail_open" => c.fail_open = true,
                None if a == "debug" => c.debug = true,
                _ => unknown.push(a.clone()),
            }
        }
        (c, unknown)
    }
}

/// What the module needs from PAM, so the logic can be tested without libpam.
pub trait Ui {
    fn info(&self, msg: &str);
    fn error(&self, msg: &str);
    fn log(&self, msg: &str);
}

/// Outcome of the gate, mapped to a PAM return code by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not a managed child.
    Ignore,
    Allow,
    Deny,
}

pub struct LoginInfo<'a> {
    pub user: &'a str,
    pub service: &'a str,
    pub tty: Option<&'a str>,
    pub rhost: Option<&'a str>,
}

fn format_minutes(secs: u64) -> String {
    let m = secs.div_ceil(60);
    match m {
        1 => "1 minute".into(),
        m if m < 60 || m % 60 != 0 => format!("{m} minutes"),
        60 => "1 hour".into(),
        m => format!("{} hours", m / 60),
    }
}

fn format_waited(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// Decide whether this login may continue. `is_child` is passed in so tests
/// don't depend on the machine's groups.
pub fn gate(cfg: &Config, login: &LoginInfo, is_child: io::Result<bool>, ui: &dyn Ui) -> Outcome {
    match is_child {
        Ok(false) => return Outcome::Ignore,
        Ok(true) => {}
        Err(e) => {
            // Can't tell: treat as a child, so a broken lookup can't be used to skip the gate.
            ui.log(&format!("group lookup for {} failed: {e}", login.user));
        }
    }

    let unavailable = |why: &str| {
        ui.log(&format!("agent unavailable for {}: {why}", login.user));
        if cfg.fail_open {
            Outcome::Allow
        } else {
            ui.error("Family Safety is not running on this computer. Please ask a parent.");
            Outcome::Deny
        }
    };

    let stream = match UnixStream::connect(&cfg.socket) {
        Ok(s) => s,
        Err(e) => return unavailable(&e.to_string()),
    };
    let req = Request::Login {
        user: login.user.into(),
        service: login.service.into(),
        tty: login.tty.map(Into::into),
        rhost: login.rhost.map(Into::into),
    };
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => return unavailable(&e.to_string()),
    };
    if let Err(e) = write_line(&mut writer, &req) {
        return unavailable(&e.to_string());
    }

    let started = Instant::now();
    let mut reader = BufReader::new(stream);
    let mut announced = false;
    loop {
        let left = cfg.timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            ui.error("No answer from a parent yet. Try again later.");
            return Outcome::Deny;
        }
        let wait = left.min(cfg.refresh);
        if let Err(e) = reader.get_ref().set_read_timeout(Some(wait)) {
            return unavailable(&e.to_string());
        }
        match read_line::<_, Reply>(&mut reader) {
            Ok(Some(Reply::Unmanaged)) => return Outcome::Ignore,
            Ok(Some(Reply::Granted { remaining_secs })) => {
                if announced {
                    ui.info(&format!(
                        "Approved: you have {}.",
                        format_minutes(remaining_secs)
                    ));
                }
                ui.log(&format!("{} allowed, {remaining_secs}s left", login.user));
                return Outcome::Allow;
            }
            Ok(Some(Reply::Pending { message })) => {
                ui.info(&message);
                announced = true;
            }
            Ok(Some(Reply::Denied { message })) => {
                ui.error(&message);
                return Outcome::Deny;
            }
            Ok(Some(Reply::TimedOut)) => {
                ui.error("No answer from a parent yet. Try again later.");
                return Outcome::Deny;
            }
            Ok(Some(other)) => return unavailable(&format!("unexpected reply {other:?}")),
            Ok(None) => return unavailable("agent closed the connection"),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                // At the deadline the loop says "no answer" next; skip the extra line.
                if started.elapsed() < cfg.timeout {
                    ui.info(&format!(
                        "Still waiting for a parent to approve… ({})",
                        format_waited(started.elapsed())
                    ));
                }
            }
            Err(e) => return unavailable(&e.to_string()),
        }
    }
}

struct PamUi<'a> {
    pamh: &'a Pam,
    debug: bool,
}

impl Ui for PamUi<'_> {
    fn info(&self, msg: &str) {
        let _ = self.pamh.conv(Some(msg), PamMsgStyle::TEXT_INFO);
    }
    fn error(&self, msg: &str) {
        let _ = self.pamh.conv(Some(msg), PamMsgStyle::ERROR_MSG);
    }
    fn log(&self, msg: &str) {
        if self.debug {
            let _ = self.pamh.syslog(LogLvl::DEBUG, msg);
        } else {
            let _ = self.pamh.syslog(LogLvl::INFO, msg);
        }
    }
}

fn cstr_item(r: pamsm::PamResult<Option<&std::ffi::CStr>>) -> Option<String> {
    r.ok()
        .flatten()
        .and_then(|c| c.to_str().ok())
        .map(str::to_owned)
}

fn acct(pamh: &Pam, args: &[String]) -> PamError {
    let (cfg, unknown) = Config::from_args(args);
    let ui = PamUi {
        pamh,
        debug: cfg.debug,
    };
    for a in unknown {
        ui.log(&format!("ignoring unknown argument {a:?}"));
    }
    let Some(user) = cstr_item(pamh.get_cached_user()) else {
        return PamError::USER_UNKNOWN;
    };
    let service = cstr_item(pamh.get_service()).unwrap_or_default();
    let rhost = cstr_item(pamh.get_rhost());
    // TTY is not exposed by pamsm yet; the agent only logs it, so leave it out for now.
    let tty: Option<String> = None;
    let login = LoginInfo {
        user: &user,
        service: &service,
        tty: tty.as_deref(),
        rhost: rhost.as_deref(),
    };
    let is_child = lfs_proto::is_member(&user, &cfg.group);
    match gate(&cfg, &login, is_child, &ui) {
        Outcome::Ignore => PamError::IGNORE,
        Outcome::Allow => PamError::SUCCESS,
        Outcome::Deny => PamError::PERM_DENIED,
    }
}

pub struct PamLfs;

impl PamServiceModule for PamLfs {
    fn acct_mgmt(pamh: Pam, _flags: PamFlags, args: Vec<String>) -> PamError {
        // Never let a panic unwind into the login process.
        catch_unwind(AssertUnwindSafe(|| acct(&pamh, &args))).unwrap_or(PamError::PERM_DENIED)
    }
}

pam_module!(PamLfs);

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::net::UnixListener;
    use std::thread;

    #[derive(Default)]
    struct Rec(RefCell<Vec<String>>);
    impl Ui for Rec {
        fn info(&self, m: &str) {
            self.0.borrow_mut().push(format!("info: {m}"));
        }
        fn error(&self, m: &str) {
            self.0.borrow_mut().push(format!("error: {m}"));
        }
        fn log(&self, _: &str) {}
    }

    fn login() -> LoginInfo<'static> {
        LoginInfo {
            user: "kid",
            service: "gdm-password",
            tty: None,
            rhost: None,
        }
    }

    /// Start a fake agent that answers with `replies`, pausing `gap` between them.
    fn fake_agent(replies: Vec<Reply>, gap: Duration) -> (tempdir::Dir, Config) {
        let dir = tempdir::Dir::new();
        let path = dir.path("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let req: Request = read_line(&mut r).unwrap().unwrap();
            assert!(matches!(req, Request::Login { .. }));
            let mut w = s;
            for rep in replies {
                write_line(&mut w, &rep).unwrap();
                thread::sleep(gap);
            }
            thread::sleep(Duration::from_secs(5));
        });
        let cfg = Config {
            socket: path,
            ..Config::default()
        };
        (dir, cfg)
    }

    mod tempdir {
        pub struct Dir(std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let p = std::env::temp_dir().join(format!(
                    "pam-lfs-test-{}-{:?}",
                    std::process::id(),
                    std::thread::current().id()
                ));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
            pub fn path(&self, f: &str) -> String {
                self.0.join(f).to_string_lossy().into_owned()
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn parses_args() {
        let args: Vec<String> = [
            "socket=/tmp/s",
            "timeout=5",
            "refresh=0",
            "fail_open",
            "debug",
            "bogus",
        ]
        .map(String::from)
        .into();
        let (c, unknown) = Config::from_args(&args);
        assert_eq!(c.socket, "/tmp/s");
        assert_eq!(c.timeout, Duration::from_secs(5));
        assert_eq!(c.refresh, Duration::from_secs(30), "refresh=0 is rejected");
        assert!(c.fail_open && c.debug);
        assert_eq!(unknown, vec!["refresh=0", "bogus"]);
    }

    #[test]
    fn non_child_is_ignored_without_agent() {
        let cfg = Config {
            socket: "/nonexistent".into(),
            ..Config::default()
        };
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(false), &ui), Outcome::Ignore);
        assert!(ui.0.borrow().is_empty());
    }

    #[test]
    fn agent_down_fails_closed() {
        let cfg = Config {
            socket: "/nonexistent".into(),
            ..Config::default()
        };
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        assert!(ui.0.borrow()[0].starts_with("error: Family Safety is not running"));
    }

    #[test]
    fn agent_down_fail_open() {
        let cfg = Config {
            socket: "/nonexistent".into(),
            fail_open: true,
            ..Config::default()
        };
        assert_eq!(
            gate(&cfg, &login(), Ok(true), &Rec::default()),
            Outcome::Allow
        );
    }

    #[test]
    fn group_lookup_error_still_gates() {
        let cfg = Config {
            socket: "/nonexistent".into(),
            ..Config::default()
        };
        let err = Err(io::Error::other("nss down"));
        assert_eq!(gate(&cfg, &login(), err, &Rec::default()), Outcome::Deny);
    }

    #[test]
    fn active_grant_allows_silently() {
        let (_d, cfg) = fake_agent(
            vec![Reply::Granted {
                remaining_secs: 600,
            }],
            Duration::ZERO,
        );
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Allow);
        assert!(ui.0.borrow().is_empty());
    }

    #[test]
    fn pending_then_approved() {
        let (_d, cfg) = fake_agent(
            vec![
                Reply::Pending {
                    message: "Waiting…".into(),
                },
                Reply::Granted {
                    remaining_secs: 1800,
                },
            ],
            Duration::from_millis(50),
        );
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Allow);
        assert_eq!(
            *ui.0.borrow(),
            vec!["info: Waiting…", "info: Approved: you have 30 minutes."]
        );
    }

    #[test]
    fn pending_then_denied() {
        let (_d, cfg) = fake_agent(
            vec![
                Reply::Pending {
                    message: "Waiting…".into(),
                },
                Reply::Denied {
                    message: "Not now.".into(),
                },
            ],
            Duration::from_millis(50),
        );
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        assert_eq!(ui.0.borrow().last().unwrap(), "error: Not now.");
    }

    #[test]
    fn refreshes_then_times_out() {
        let (_d, mut cfg) = fake_agent(
            vec![Reply::Pending {
                message: "Waiting…".into(),
            }],
            Duration::ZERO,
        );
        cfg.refresh = Duration::from_secs(1);
        cfg.timeout = Duration::from_millis(2500);
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        let msgs = ui.0.borrow();
        assert!(msgs
            .iter()
            .any(|m| m.starts_with("info: Still waiting for a parent to approve… (0:01)")));
        assert!(msgs
            .last()
            .unwrap()
            .starts_with("error: No answer from a parent"));
    }

    #[test]
    fn minutes_text() {
        assert_eq!(format_minutes(30), "1 minute");
        assert_eq!(format_minutes(900), "15 minutes");
        assert_eq!(format_minutes(3600), "1 hour");
        assert_eq!(format_minutes(5400), "90 minutes");
        assert_eq!(format_minutes(7200), "2 hours");
    }
}
