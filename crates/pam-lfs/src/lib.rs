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
//! | `refresh=SECONDS`   | `15`                   | repeat the "still waiting" message this often  |
//! | `ask_again=N`       | `0`                    | after "not now" or no answer, offer to ask again up to N times |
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
    /// How many times the child may ask again in one login attempt.
    pub ask_again: u32,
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
            // A woken GNOME login screen blanks again after 30 s of no input,
            // so refresh often enough that what the child sees on waking is current.
            refresh: Duration::from_secs(15),
            ask_again: 0,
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
                Some(("ask_again", v)) if v.parse::<u32>().is_ok() => {
                    c.ask_again = v.parse().unwrap()
                }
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
    /// Ask the child something. Returns what they typed, or `None` if they cancelled.
    fn prompt(&self, msg: &str) -> Option<String>;
    fn log(&self, msg: &str);
}

/// Shown after "not now" or no answer when `ask_again` is set. Leaving the
/// child at a question keeps our message on the GNOME login screen, which
/// otherwise replaces it with "Sorry, password authentication didn't work"
/// as soon as the module fails.
pub const ASK_AGAIN_PROMPT: &str = "Press Enter to ask again";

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

    let mut asked_again = 0;
    loop {
        match ask(cfg, login, ui) {
            Step::Ignore => return Outcome::Ignore,
            Step::Allow => return Outcome::Allow,
            Step::AskAgain if asked_again < cfg.ask_again => {
                asked_again += 1;
                if ui.prompt(ASK_AGAIN_PROMPT).is_none() {
                    return Outcome::Deny;
                }
                ui.log(&format!("{} asks again", login.user));
            }
            Step::AskAgain if cfg.ask_again > 0 => {
                // No asks left. Failing now would make GDM cover our message
                // with "Sorry, password authentication didn't work", so stay
                // at a question until the child goes back (Escape) or the
                // login screen gives up by itself.
                ui.log(&format!("{} has no asks left", login.user));
                ui.error(NO_ASKS_LEFT);
                for _ in 0..HOLD_PROMPTS {
                    if ui.prompt(GO_BACK_PROMPT).is_none() {
                        break;
                    }
                }
                return Outcome::Deny;
            }
            Step::AskAgain | Step::Deny => return Outcome::Deny,
        }
    }
}

/// Shown when the child has used up `ask_again`.
/// Short enough for the GNOME login screen's password field.
pub const GO_BACK_PROMPT: &str = "Press Escape to go back";

/// Shown above [`GO_BACK_PROMPT`].
pub const NO_ASKS_LEFT: &str = "No more asks for now. Ask again later.";

/// Pressing Enter at the last question just asks it again, up to this many
/// times, in case a client answers questions by itself.
const HOLD_PROMPTS: u32 = 50;

const NO_ANSWER: &str = "No answer from a parent yet. Try again later.";

/// Shown after [`Reply::AskCode`]: a parent code from their authenticator app.
pub const CODE_PROMPT: &str = "Parent code (or press Enter to wait)";

enum Step {
    Ignore,
    Allow,
    Deny,
    /// Refused, but asking again could help.
    AskAgain,
}

/// Send one login request to the agent and wait for the answer.
fn ask(cfg: &Config, login: &LoginInfo, ui: &dyn Ui) -> Step {
    let unavailable = |why: &str| {
        ui.log(&format!("agent unavailable for {}: {why}", login.user));
        if cfg.fail_open {
            Step::Allow
        } else {
            ui.error("Family Safety is not running on this computer. Please ask a parent.");
            Step::Deny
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

    let mut started = Instant::now();
    let mut reader = BufReader::new(stream);
    let mut announced = false;
    loop {
        let left = cfg.timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            ui.error(NO_ANSWER);
            return Step::AskAgain;
        }
        let wait = left.min(cfg.refresh);
        if let Err(e) = reader.get_ref().set_read_timeout(Some(wait)) {
            return unavailable(&e.to_string());
        }
        match read_line::<_, Reply>(&mut reader) {
            Ok(Some(Reply::Unmanaged)) => return Step::Ignore,
            Ok(Some(Reply::Granted { remaining_secs })) => {
                if announced {
                    ui.info(&format!(
                        "Approved: you have {}.",
                        format_minutes(remaining_secs)
                    ));
                }
                ui.log(&format!("{} allowed, {remaining_secs}s left", login.user));
                return Step::Allow;
            }
            Ok(Some(Reply::Pending { message })) => {
                ui.info(&message);
                announced = true;
            }
            Ok(Some(Reply::Denied {
                message,
                can_ask_again,
            })) => {
                ui.error(&message);
                return if can_ask_again {
                    Step::AskAgain
                } else {
                    Step::Deny
                };
            }
            Ok(Some(Reply::AskCode { message })) => {
                ui.info(&message);
                let Some(code) = ui.prompt(CODE_PROMPT) else {
                    return Step::Deny;
                };
                let code = Request::Code {
                    code: code.trim().chars().take(32).collect(),
                };
                if let Err(e) = write_line(&mut writer, &code) {
                    return unavailable(&e.to_string());
                }
                // Time spent typing doesn't count against waiting for a parent.
                started = Instant::now();
                announced = false;
            }
            Ok(Some(Reply::TimedOut)) => {
                ui.error(NO_ANSWER);
                return Step::AskAgain;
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
    fn prompt(&self, msg: &str) -> Option<String> {
        match self.pamh.conv(Some(msg), PamMsgStyle::PROMPT_ECHO_ON) {
            Ok(answer) => Some(
                answer
                    .and_then(|c| c.to_str().ok())
                    .unwrap_or_default()
                    .to_owned(),
            ),
            Err(_) => None,
        }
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

    /// Records what the child would see; answers `.1` prompts, then cancels.
    /// Answers are taken from `.2` in order, then empty.
    #[derive(Default)]
    struct Rec(
        RefCell<Vec<String>>,
        std::cell::Cell<u32>,
        RefCell<std::collections::VecDeque<String>>,
    );
    impl Ui for Rec {
        fn prompt(&self, m: &str) -> Option<String> {
            self.0.borrow_mut().push(format!("prompt: {m}"));
            let left = self.1.get();
            self.1.set(left.saturating_sub(1));
            (left > 0).then(|| self.2.borrow_mut().pop_front().unwrap_or_default())
        }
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
        fake_agent_calls(vec![replies], gap)
    }

    /// Like `fake_agent`, answering one connection per entry of `calls`.
    fn fake_agent_calls(calls: Vec<Vec<Reply>>, gap: Duration) -> (tempdir::Dir, Config) {
        let dir = tempdir::Dir::new();
        let path = dir.path("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            let mut open = Vec::new();
            for replies in calls {
                let (s, _) = listener.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let req: Request = read_line(&mut r).unwrap().unwrap();
                assert!(matches!(req, Request::Login { .. }));
                let mut w = s;
                for rep in replies {
                    write_line(&mut w, &rep).unwrap();
                    thread::sleep(gap);
                }
                open.push(w);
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

    /// A fake agent that asks for a code, checks what the module sends back
    /// and answers each code with the next reply.
    fn code_agent(answers: Vec<(&'static str, Reply)>) -> (tempdir::Dir, Config) {
        let dir = tempdir::Dir::new();
        let path = dir.path("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut w = s;
            let req: Request = read_line(&mut r).unwrap().unwrap();
            assert!(matches!(req, Request::Login { .. }));
            write_line(
                &mut w,
                &Reply::AskCode {
                    message: "Can't reach the hub.".into(),
                },
            )
            .unwrap();
            for (want, reply) in answers {
                let got: Request = read_line(&mut r).unwrap().unwrap();
                assert_eq!(got, Request::Code { code: want.into() });
                write_line(&mut w, &reply).unwrap();
            }
            thread::sleep(Duration::from_secs(5));
        });
        let cfg = Config {
            socket: path,
            ..Config::default()
        };
        (dir, cfg)
    }

    #[test]
    fn parent_code_wrong_then_right() {
        let (_d, cfg) = code_agent(vec![
            (
                "111111",
                Reply::AskCode {
                    message: "That code didn't work.".into(),
                },
            ),
            (
                "123456",
                Reply::Granted {
                    remaining_secs: 3600,
                },
            ),
        ]);
        let ui = Rec(
            RefCell::default(),
            5.into(),
            RefCell::new([" 111111 ".to_owned(), "123456".to_owned()].into()),
        );
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Allow);
        assert_eq!(
            *ui.0.borrow(),
            vec![
                "info: Can't reach the hub.",
                "prompt: Parent code (or press Enter to wait)",
                "info: That code didn't work.",
                "prompt: Parent code (or press Enter to wait)",
            ]
        );
    }

    #[test]
    fn parent_code_skipped_then_approved_here() {
        let (_d, cfg) = code_agent(vec![(
            "",
            Reply::Pending {
                message: "Waiting for a parent to approve on this computer…".into(),
            },
        )]);
        // After the code, the agent sends nothing more: the module waits.
        let mut cfg = cfg;
        cfg.timeout = Duration::from_millis(300);
        cfg.refresh = Duration::from_millis(100);
        let ui = Rec(RefCell::default(), 1.into(), Default::default());
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        let msgs = ui.0.borrow();
        assert_eq!(
            msgs[2],
            "info: Waiting for a parent to approve on this computer…"
        );
        assert_eq!(
            msgs.last().unwrap(),
            "error: No answer from a parent yet. Try again later."
        );
    }

    #[test]
    fn parent_code_cancelled() {
        let (_d, cfg) = code_agent(vec![]);
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
    }

    #[test]
    fn parses_args() {
        let args: Vec<String> = [
            "socket=/tmp/s",
            "timeout=5",
            "refresh=0",
            "fail_open",
            "debug",
            "ask_again=2",
            "bogus",
        ]
        .map(String::from)
        .into();
        let (c, unknown) = Config::from_args(&args);
        assert_eq!(c.socket, "/tmp/s");
        assert_eq!(c.timeout, Duration::from_secs(5));
        assert_eq!(c.refresh, Duration::from_secs(15), "refresh=0 is rejected");
        assert!(c.fail_open && c.debug);
        assert_eq!(c.ask_again, 2);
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
                    can_ask_again: true,
                },
            ],
            Duration::from_millis(50),
        );
        let ui = Rec::default();
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        assert_eq!(
            ui.0.borrow().last().unwrap(),
            "error: Not now.",
            "ask_again is off by default"
        );
    }

    fn not_now() -> Vec<Reply> {
        vec![Reply::Denied {
            message: "A parent said not now.".into(),
            can_ask_again: true,
        }]
    }

    #[test]
    fn asks_again_after_not_now() {
        let (_d, mut cfg) = fake_agent_calls(
            vec![
                not_now(),
                vec![Reply::Granted {
                    remaining_secs: 900,
                }],
            ],
            Duration::ZERO,
        );
        cfg.ask_again = 3;
        let ui = Rec(RefCell::default(), 1.into(), Default::default());
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Allow);
        assert_eq!(
            *ui.0.borrow(),
            vec![
                "error: A parent said not now.",
                "prompt: Press Enter to ask again"
            ]
        );
    }

    #[test]
    fn ask_again_cancelled_or_used_up() {
        let (_d, mut cfg) = fake_agent_calls(vec![not_now(), not_now()], Duration::ZERO);
        cfg.ask_again = 1;
        let ui = Rec(RefCell::default(), 5.into(), Default::default());
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        let msgs = ui.0.borrow();
        let prompts: Vec<_> = msgs.iter().filter(|m| m.starts_with("prompt")).collect();
        assert_eq!(
            prompts[0], "prompt: Press Enter to ask again",
            "only ask_again=1 extra request"
        );
        assert!(
            prompts[1..]
                .iter()
                .all(|p| *p == "prompt: Press Escape to go back"),
            "then hold at a question that only goes back: {prompts:?}"
        );
        assert_eq!(prompts.len(), 6, "1 ask, 4 Enters held, then Escape");
        assert!(msgs.contains(&"error: No more asks for now. Ask again later.".to_owned()));
        drop(msgs);

        let (_d, mut cfg) = fake_agent_calls(vec![not_now()], Duration::ZERO);
        cfg.ask_again = 3;
        let ui = Rec::default(); // cancels the prompt
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
    }

    #[test]
    fn final_refusal_does_not_offer_asking_again() {
        let (_d, mut cfg) = fake_agent(
            vec![Reply::Denied {
                message: "Ask a parent to add you first.".into(),
                can_ask_again: false,
            }],
            Duration::ZERO,
        );
        cfg.ask_again = 3;
        let ui = Rec(RefCell::default(), 5.into(), Default::default());
        assert_eq!(gate(&cfg, &login(), Ok(true), &ui), Outcome::Deny);
        assert!(!ui.0.borrow().iter().any(|m| m.starts_with("prompt")));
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
