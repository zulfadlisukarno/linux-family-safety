//! Unix socket server, timer thread and the shared agent state.

use crate::hub::{self, HubLink, HubReply};
use crate::offline::{self, CodeError, Offline, Plan};
use crate::state::{saved_differs, Action, SavedGrant, State};
use crate::{enforce, web, Options};
use lfs_net::client::HubClient;
use lfs_proto::{read_line, write_line, Reply, Request, UserReply, UserRequest};
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub struct Agent {
    state: Mutex<State>,
    changed: Condvar,
    group: String,
    wait: Duration,
    hub: Option<Arc<HubLink>>,
    pub offline: Offline,
    /// The hub asked for the boot password.
    pub send_recovery_password: AtomicBool,
}

/// What happened after asking the child for a parent code.
enum CodeStep {
    /// The login has its answer, or the child left.
    Done,
    /// No code: wait for a parent to approve on this computer.
    WaitHere,
}

impl Agent {
    pub fn new(
        group: String,
        wait: Duration,
        grace: Duration,
        hub: Option<Arc<HubLink>>,
        offline: Offline,
    ) -> Self {
        Self {
            state: Mutex::new(State::new(grace)),
            changed: Condvar::new(),
            group,
            wait,
            hub,
            offline,
            send_recovery_password: AtomicBool::new(false),
        }
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    /// Wake logins that are waiting, after the state changed.
    pub fn notify(&self) {
        self.changed.notify_all();
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves usable data; keep going.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn approve(&self, user: &str, minutes: u32) -> Reply {
        if !lfs_proto::is_valid_username(user) {
            return Reply::Error {
                message: "invalid user name".into(),
            };
        }
        let r = self.lock().approve(user, minutes, Instant::now());
        self.changed.notify_all();
        match r {
            Ok(left) => {
                eprintln!("approved {user}: {minutes} min, {}s left", left.as_secs());
                Reply::Ok
            }
            Err(message) => Reply::Error { message },
        }
    }

    pub fn deny(&self, user: &str) -> Reply {
        let r = self.lock().deny(user, Instant::now());
        self.changed.notify_all();
        match r {
            Ok(()) => {
                eprintln!("denied {user}");
                Reply::Ok
            }
            Err(message) => Reply::Error { message },
        }
    }

    pub fn revoke(&self, user: &str) -> Reply {
        let r = self.lock().revoke(user, Instant::now());
        match r {
            Ok(()) => {
                eprintln!("revoked {user}");
                Reply::Ok
            }
            Err(message) => Reply::Error { message },
        }
    }

    pub fn status(&self) -> Reply {
        let (pending, grants) = self.lock().status(Instant::now());
        Reply::Status { pending, grants }
    }

    /// Handle a login: answer straight away, or wait for a parent while
    /// the PAM module shows the waiting message.
    /// Give `minutes` on this computer, as a local grant the hub hears about later.
    fn grant_here(
        &self,
        user: &str,
        minutes: u32,
        why: &str,
        out: &mut UnixStream,
    ) -> io::Result<()> {
        let r = self.lock().approve(user, minutes, Instant::now());
        self.notify();
        match r {
            Ok(left) => {
                eprintln!("{user}: {minutes} min {why} (hub out of reach)");
                write_line(
                    out,
                    &Reply::Granted {
                        remaining_secs: left.as_secs(),
                    },
                )
            }
            Err(message) => write_line(out, &Reply::Error { message }),
        }
    }

    /// Ask for a parent code until one works, the child gives up, or they
    /// choose to wait for a parent here.
    fn code_login(
        &self,
        user: &str,
        minutes: u32,
        reader: &mut BufReader<UnixStream>,
        out: &mut UnixStream,
    ) -> io::Result<CodeStep> {
        let mut message: String =
            "Can't reach the Family Safety hub. A parent can give you a code from their authenticator app."
                .into();
        // The login screen may sit at the question for minutes.
        reader
            .get_ref()
            .set_read_timeout(Some(self.wait + Duration::from_secs(60)))?;
        loop {
            write_line(
                out,
                &Reply::AskCode {
                    message: message.clone(),
                },
            )?;
            let code = match read_line::<_, Request>(reader) {
                Ok(Some(Request::Code { code })) => code,
                Ok(Some(_)) => {
                    write_line(
                        out,
                        &Reply::Error {
                            message: "expected a code".into(),
                        },
                    )?;
                    return Ok(CodeStep::Done);
                }
                // The login screen gave up.
                Ok(None) | Err(_) => return Ok(CodeStep::Done),
            };
            if code.trim().is_empty() {
                return Ok(CodeStep::WaitHere);
            }
            match self.offline.check_code(&code, offline::unix_now()) {
                Ok(()) => {
                    self.grant_here(user, minutes, "with a parent code", out)?;
                    return Ok(CodeStep::Done);
                }
                Err(CodeError::Wrong) => {
                    eprintln!("{user}: wrong parent code");
                    message = "That code didn't work. Check it and try again.".into();
                }
                Err(CodeError::Locked(secs)) => {
                    eprintln!("{user}: too many wrong parent codes");
                    write_line(
                        out,
                        &Reply::Denied {
                            message: format!(
                                "Too many wrong codes. Try again in {}.",
                                offline::wait_text(secs)
                            ),
                            can_ask_again: true,
                        },
                    )?;
                    return Ok(CodeStep::Done);
                }
            }
        }
    }

    /// The hub can't be reached: follow the child's rule for that. Returns
    /// the message to show while waiting for a parent on this computer, or
    /// `None` if the login has its answer.
    fn hub_unreachable(
        &self,
        user: &str,
        reader: &mut BufReader<UnixStream>,
        out: &mut UnixStream,
    ) -> io::Result<Option<String>> {
        let waiting_here =
            "Can't reach the Family Safety hub. A parent can approve on this computer.";
        match self
            .offline
            .plan(user, &offline::today(), offline::unix_now())
        {
            Plan::WaitHere => Ok(Some(waiting_here.into())),
            Plan::Block => {
                eprintln!("{user}: hub out of reach, logins blocked");
                write_line(
                    out,
                    &Reply::Denied {
                        message: "Can't reach the Family Safety hub. Try again later.".into(),
                        can_ask_again: true,
                    },
                )?;
                Ok(None)
            }
            Plan::Daily { minutes } => {
                self.grant_here(user, minutes, "for today", out)?;
                Ok(None)
            }
            Plan::Code { minutes } => {
                if let Some(secs) = self.offline.locked_for(offline::unix_now()) {
                    return Ok(Some(format!(
                        "Can't reach the Family Safety hub. Too many wrong codes: try a code again in {}, or a parent can approve on this computer.",
                        offline::wait_text(secs)
                    )));
                }
                Ok(match self.code_login(user, minutes, reader, out)? {
                    CodeStep::Done => None,
                    CodeStep::WaitHere => {
                        Some("Waiting for a parent to approve on this computer…".into())
                    }
                })
            }
        }
    }

    fn login(
        self: &Arc<Self>,
        user: &str,
        service: &str,
        reader: &mut BufReader<UnixStream>,
        out: &mut UnixStream,
    ) -> io::Result<()> {
        let managed = lfs_proto::is_valid_username(user)
            && lfs_proto::is_member(user, &self.group).unwrap_or(true);
        if !managed {
            return write_line(out, &Reply::Unmanaged);
        }
        let now = Instant::now();
        let st = self.lock();
        if let Some(left) = st.remaining(user, now) {
            return write_line(
                out,
                &Reply::Granted {
                    remaining_secs: left.as_secs(),
                },
            );
        }
        drop(st);

        // Ask the hub first, if this computer is paired.
        let mut message = "Waiting for a parent to approve…".to_owned();
        let mut hub_wait: Option<(HubClient, i64)> = None;
        if let Some(client) = self.hub.as_ref().and_then(|h| h.client()) {
            let link = self.hub.as_ref().expect("checked above");
            match link.login(&client, user, service) {
                Ok(HubReply::Granted { remaining_secs }) => {
                    let left = Duration::from_secs(remaining_secs.max(1) as u64);
                    self.lock().set_hub_grant(user, left, Instant::now());
                    return write_line(
                        out,
                        &Reply::Granted {
                            remaining_secs: left.as_secs(),
                        },
                    );
                }
                Ok(HubReply::UnknownChild) => {
                    return write_line(
                        out,
                        &Reply::Denied {
                            message: "Ask a parent to add you in Family Safety first.".into(),
                            can_ask_again: false,
                        },
                    );
                }
                Ok(HubReply::Pending { request_id }) => hub_wait = Some((client, request_id)),
                Ok(HubReply::Denied) => {
                    return write_line(
                        out,
                        &Reply::Denied {
                            message: "A parent said not now.".into(),
                            can_ask_again: true,
                        },
                    );
                }
                Ok(other) => eprintln!("unexpected answer from the hub: {other:?}"),
                Err(_) => match self.hub_unreachable(user, reader, out)? {
                    Some(m) => message = m,
                    None => return Ok(()),
                },
            }
        }

        let mut st = self.lock();
        let denials = st.denial_count(user);
        st.add_waiter(user, service, now);
        drop(st);
        eprintln!("{user} is waiting for approval ({service})");
        let stop_hub = Arc::new(AtomicBool::new(false));
        if let Some((client, id)) = &hub_wait {
            hub::wait_for_answer(
                Arc::clone(self),
                client.clone(),
                user.to_owned(),
                *id,
                stop_hub.clone(),
            );
        }

        let res = write_line(out, &Reply::Pending { message }).and_then(|()| {
            let deadline = now + self.wait;
            let mut st = self.lock();
            let reply = loop {
                let now = Instant::now();
                if let Some(left) = st.remaining(user, now) {
                    break Reply::Granted {
                        remaining_secs: left.as_secs(),
                    };
                }
                if st.denial_count(user) != denials {
                    break Reply::Denied {
                        message: "A parent said not now.".into(),
                        can_ask_again: true,
                    };
                }
                if now >= deadline {
                    break Reply::TimedOut;
                }
                if peer_gone(out) {
                    // The login screen gave up (timeout, cancel): drop the request
                    // so parents don't see a stale one.
                    eprintln!("{user} stopped waiting");
                    return Ok(());
                }
                let step = (deadline - now).min(Duration::from_secs(1));
                st = self
                    .changed
                    .wait_timeout(st, step)
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            };
            drop(st);
            write_line(out, &reply)
        });
        stop_hub.store(true, Ordering::Relaxed);
        if let Some((client, id)) = hub_wait {
            // If the login ended without an answer, take the request off the
            // parents' screen now. Harmless if it was already answered.
            hub::cancel_request(client, id);
        }
        self.lock().remove_waiter(user);
        res
    }

    fn handle(self: &Arc<Self>, stream: UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut out = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        let Some(req) = read_line::<_, Request>(&mut reader)? else {
            return Ok(());
        };
        match req {
            Request::Login { user, service, .. } => {
                self.login(&user, &service, &mut reader, &mut out)
            }
            Request::Code { .. } => write_line(
                &mut out,
                &Reply::Error {
                    message: "a code only follows a login".into(),
                },
            ),
            Request::Approve { user, minutes } => {
                write_line(&mut out, &self.approve(&user, minutes))
            }
            Request::Deny { user } => write_line(&mut out, &self.deny(&user)),
            Request::Revoke { user } => write_line(&mut out, &self.revoke(&user)),
            Request::Status => write_line(&mut out, &self.status()),
        }
    }
}

impl Agent {
    /// Answer the helper on a child's desktop. It may only ask about the
    /// user it runs as, which the kernel tells us.
    fn handle_user(self: &Arc<Self>, stream: UnixStream) -> io::Result<()> {
        use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut out = stream.try_clone()?;
        let cred = getsockopt(&stream, PeerCredentials).map_err(io::Error::from)?;
        let user = nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(cred.uid()))
            .ok()
            .flatten()
            .map(|u| u.name)
            .filter(|n| lfs_proto::is_valid_username(n));
        let Some(req) = read_line::<_, UserRequest>(&mut BufReader::new(stream))? else {
            return Ok(());
        };
        let managed = user
            .as_deref()
            .is_some_and(|u| lfs_proto::is_member(u, &self.group).unwrap_or(false));
        let (true, Some(user)) = (managed, user) else {
            return write_line(&mut out, &UserReply::Unmanaged);
        };
        if let UserRequest::AskMore { minutes } = req {
            if let Err(message) = self.ask_more(&user, minutes) {
                return write_line(&mut out, &UserReply::Error { message });
            }
        }
        let now = Instant::now();
        let st = self.lock();
        let reply = UserReply::Time {
            remaining_secs: st.remaining(&user, now).map(|d| d.as_secs()),
            ask: st.ask_status(&user, now),
        };
        drop(st);
        write_line(&mut out, &reply)
    }

    fn ask_more(self: &Arc<Self>, user: &str, minutes: u32) -> Result<(), String> {
        self.lock().ask_more(user, minutes, Instant::now())?;
        let Some((link, client)) = self.hub.as_ref().and_then(|l| l.client().map(|c| (l, c)))
        else {
            eprintln!("{user} asks for {minutes} more minutes (approve on this computer)");
            return Ok(());
        };
        if let Err(e) = hub::ask_more(Arc::clone(self), link, client, user.to_owned(), minutes) {
            eprintln!("asking the hub for {user}: {e}");
            // Leave the request open here, so a parent can still approve on this computer.
        }
        Ok(())
    }
}

/// Has the PAM side closed its end of the connection?
fn peer_gone(s: &UnixStream) -> bool {
    use nix::sys::socket::{recv, MsgFlags};
    use std::os::fd::AsRawFd;
    let mut b = [0u8; 1];
    match recv(
        s.as_raw_fd(),
        &mut b,
        MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT,
    ) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => e != nix::errno::Errno::EAGAIN,
    }
}

fn bind_socket(path: &str, mode: u32) -> io::Result<UnixListener> {
    let p = Path::new(path);
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    }
    if p.exists() {
        // Refuse to steal the socket from another running agent.
        if UnixStream::connect(p).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("{path} is in use"),
            ));
        }
        fs::remove_file(p)?;
    }
    let l = UnixListener::bind(p)?;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))?;
    Ok(l)
}

/// Load the grants saved by an earlier run.
fn load_grants(path: &Path) -> Vec<SavedGrant> {
    match fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            eprintln!("ignoring {}: {e}", path.display());
            Vec::new()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.display());
            Vec::new()
        }
    }
}

/// Save the grants atomically, readable by root only.
fn save_grants(path: &Path, grants: &[SavedGrant]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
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
    f.write_all(&serde_json::to_vec_pretty(grants).map_err(io::Error::other)?)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

/// Wait this long after starting before locking children who are logged in
/// without time, so the first sync with the hub can bring their time back.
const SWEEP_AFTER: Duration = Duration::from_secs(20);
const SWEEP_EVERY: Duration = Duration::from_secs(15);
/// Rewrite saved grants at least this often while any are running.
const RESAVE_EVERY: Duration = Duration::from_secs(60);

/// Stop on SIGTERM or SIGINT, telling the hub first that nobody is using
/// this computer any more (it is shutting down), so parents get no alert.
fn handle_stop(agent: Arc<Agent>, link: Arc<HubLink>) -> io::Result<()> {
    use nix::sys::signal::{SigSet, Signal};
    let mut set = SigSet::empty();
    set.add(Signal::SIGTERM);
    set.add(Signal::SIGINT);
    // Block them in every thread (threads started later inherit this), and
    // wait for them in one.
    set.thread_block().map_err(io::Error::from)?;
    thread::spawn(move || {
        if let Ok(sig) = set.wait() {
            eprintln!("stopping ({sig})");
            if let Some(client) = link.client() {
                hub::report_status(&agent, &client, true);
            }
            std::process::exit(0);
        }
    });
    Ok(())
}

pub fn run(opts: Options) -> io::Result<()> {
    let link = Arc::new(HubLink::new(opts.config.clone().into()));
    let agent = Arc::new(Agent::new(
        opts.group.clone(),
        opts.wait,
        opts.grace,
        Some(link.clone()),
        Offline::load(Some(opts.offline_file.clone().into())),
    ));
    let grants_file = Path::new(&opts.grants_file).to_owned();
    let saved = load_grants(&grants_file);
    agent
        .lock()
        .restore(&saved, Instant::now(), SystemTime::now());
    if !saved.is_empty() {
        let (_, g) = agent.lock().status(Instant::now());
        eprintln!(
            "restored time for {} of {} saved grant(s)",
            g.len(),
            saved.len()
        );
    }
    handle_stop(agent.clone(), link.clone())?;
    {
        let (a, l) = (agent.clone(), link);
        thread::spawn(move || hub::sync_loop(a, l));
    }
    // Only root may use the main socket: the PAM module runs as root, and
    // approving from the command line needs sudo.
    let listener = bind_socket(&opts.socket, 0o600)?;
    // Anyone may use the user socket; it only answers about the caller.
    let user_listener = bind_socket(&opts.user_socket, 0o666)?;
    {
        let a = agent.clone();
        thread::spawn(move || {
            for conn in user_listener.incoming() {
                match conn {
                    Ok(s) => {
                        let a = a.clone();
                        thread::spawn(move || {
                            if let Err(e) = a.handle_user(s) {
                                eprintln!("user connection error: {e}");
                            }
                        });
                    }
                    Err(e) => eprintln!("accept failed: {e}"),
                }
            }
        });
    }
    eprintln!(
        "lfs-agent listening on {} (children: group {})",
        opts.socket, opts.group
    );

    if let Some(addr) = &opts.listen {
        let key = fs::read_to_string(&opts.key_file)
            .map_err(|e| io::Error::new(e.kind(), format!("reading {}: {e}", opts.key_file)))?
            .trim()
            .to_owned();
        if key.len() < 16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "parent key must be at least 16 characters",
            ));
        }
        let a = agent.clone();
        let addr = addr.clone();
        let l = std::net::TcpListener::bind(&addr)?;
        eprintln!("parent page on http://{addr}/?key=…");
        thread::spawn(move || web::serve(l, a, key));
    }

    let a = agent.clone();
    let mut last_saved = saved;
    let mut saved_at = Instant::now();
    thread::spawn(move || loop {
        let now = Instant::now();
        let mut st = a.lock();
        let actions = st.tick(now);
        let to_save = st.saved(now, SystemTime::now());
        drop(st);
        // Also save every minute while time runs, so the time left on disk
        // stays close (see `SavedGrant::left`).
        let stale = !to_save.is_empty() && now.duration_since(saved_at) >= RESAVE_EVERY;
        if stale || saved_differs(&to_save, &last_saved) {
            match save_grants(&grants_file, &to_save) {
                Ok(()) => {
                    last_saved = to_save;
                    saved_at = now;
                }
                Err(e) => eprintln!("cannot save {}: {e}", grants_file.display()),
            }
        }
        for act in actions {
            match &act {
                Action::Warn { user, secs_left } => enforce::warn(user, *secs_left),
                Action::MoreTime { user, secs_left } => enforce::more_time(user, *secs_left),
                Action::Ended { user } => enforce::ended(user),
                Action::Lock { user } => enforce::lock(user),
                Action::Terminate { user } => enforce::terminate(user),
            }
        }
        thread::sleep(Duration::from_secs(1));
    });

    let (a, group) = (agent.clone(), opts.group.clone());
    thread::spawn(move || {
        thread::sleep(SWEEP_AFTER);
        loop {
            for user in enforce::logged_in_children(&group) {
                if a.lock().logged_in_without_time(&user, Instant::now()) {
                    eprintln!("{user} is logged in without time");
                    enforce::lock(&user);
                }
            }
            thread::sleep(SWEEP_EVERY);
        }
    });

    for conn in listener.incoming() {
        match conn {
            Ok(s) => {
                let a = agent.clone();
                thread::spawn(move || {
                    if let Err(e) = a.handle(s) {
                        eprintln!("connection error: {e}");
                    }
                });
            }
            Err(e) => eprintln!("accept failed: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::{Mode, Rule, Settings};
    use lfs_net::totp;

    const SECRET: &[u8] = b"12345678901234567890";

    fn agent(mode: Mode, minutes: u32) -> Arc<Agent> {
        let off = Offline::load(None);
        off.update(Settings {
            code_secret: totp::to_base32(SECRET),
            children: vec![Rule {
                child: "kid".into(),
                mode,
                minutes,
            }],
        });
        Arc::new(Agent::new(
            "lfs-children".into(),
            Duration::from_secs(5),
            Duration::from_secs(60),
            None,
            off,
        ))
    }

    /// Run `hub_unreachable` for "kid" as the PAM side would see it.
    fn start(
        a: &Arc<Agent>,
    ) -> (
        thread::JoinHandle<Option<String>>,
        BufReader<UnixStream>,
        UnixStream,
    ) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let a = a.clone();
        let h = thread::spawn(move || {
            let mut out = theirs.try_clone().unwrap();
            let mut reader = BufReader::new(theirs);
            a.hub_unreachable("kid", &mut reader, &mut out).unwrap()
        });
        (h, BufReader::new(ours.try_clone().unwrap()), ours)
    }

    fn next(r: &mut BufReader<UnixStream>) -> Reply {
        read_line(r).unwrap().unwrap()
    }

    fn send_code(w: &mut UnixStream, code: &str) {
        write_line(w, &Request::Code { code: code.into() }).unwrap();
    }

    #[test]
    fn parent_code_gives_time_once() {
        let a = agent(Mode::Code, 45);
        let (h, mut r, mut w) = start(&a);
        assert!(
            matches!(next(&mut r), Reply::AskCode { message } if message.starts_with("Can't reach"))
        );
        send_code(&mut w, "000000");
        assert!(
            matches!(next(&mut r), Reply::AskCode { message } if message.contains("didn't work"))
        );
        let now = offline::unix_now();
        let good = totp::format_code(totp::code_at(SECRET, totp::step(now)));
        send_code(&mut w, &good);
        match next(&mut r) {
            Reply::Granted { remaining_secs } => assert!((2690..=2700).contains(&remaining_secs)),
            other => panic!("{other:?}"),
        }
        assert_eq!(h.join().unwrap(), None);
        let local = a.lock().local_grants(Instant::now());
        assert_eq!(local.len(), 1, "reported to the hub later as local time");

        // The same code again: refused.
        let (h, mut r, mut w) = start(&a);
        next(&mut r);
        send_code(&mut w, &good);
        assert!(
            matches!(next(&mut r), Reply::AskCode { message } if message.contains("didn't work"))
        );
        // Enter with no code: wait for a parent here.
        send_code(&mut w, "");
        assert_eq!(
            h.join().unwrap().as_deref(),
            Some("Waiting for a parent to approve on this computer…")
        );
    }

    #[test]
    fn too_many_wrong_codes() {
        let a = agent(Mode::Code, 30);
        let (h, mut r, mut w) = start(&a);
        next(&mut r);
        for _ in 1..offline::MAX_FAILS {
            send_code(&mut w, "000000");
            assert!(matches!(next(&mut r), Reply::AskCode { .. }));
        }
        send_code(&mut w, "000000");
        assert!(matches!(
            next(&mut r),
            Reply::Denied { message, can_ask_again: true } if message == "Too many wrong codes. Try again in 5 minutes."
        ));
        assert_eq!(h.join().unwrap(), None);
        // Next login: no code question while stopped.
        let (h, _r, _w) = start(&a);
        assert!(h.join().unwrap().unwrap().contains("Too many wrong codes"));
    }

    #[test]
    fn daily_then_code() {
        let a = agent(Mode::Daily, 20);
        let (h, mut r, _w) = start(&a);
        assert!(matches!(next(&mut r), Reply::Granted { remaining_secs } if remaining_secs > 1190));
        assert_eq!(h.join().unwrap(), None);
        let (h, mut r, w) = start(&a);
        assert!(matches!(next(&mut r), Reply::AskCode { .. }));
        drop(w.shutdown(std::net::Shutdown::Both));
        assert_eq!(h.join().unwrap(), None, "the login screen gave up");
    }

    #[test]
    fn blocked() {
        let a = agent(Mode::Block, 60);
        let (h, mut r, _w) = start(&a);
        assert!(matches!(
            next(&mut r),
            Reply::Denied {
                can_ask_again: true,
                ..
            }
        ));
        assert_eq!(h.join().unwrap(), None);
        assert!(a.lock().local_grants(Instant::now()).is_empty());
    }

    #[test]
    fn never_synced_waits_here() {
        let a = Arc::new(Agent::new(
            "g".into(),
            Duration::from_secs(5),
            Duration::from_secs(60),
            None,
            Offline::load(None),
        ));
        let (h, _r, _w) = start(&a);
        assert!(h
            .join()
            .unwrap()
            .unwrap()
            .contains("approve on this computer"));
    }
}
