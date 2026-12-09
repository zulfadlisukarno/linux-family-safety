//! Unix socket server, timer thread and the shared agent state.

use crate::state::{Action, State};
use crate::{enforce, web, Options};
use lfs_proto::{read_line, write_line, Reply, Request};
use std::fs;
use std::io::{self, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

pub struct Agent {
    state: Mutex<State>,
    changed: Condvar,
    group: String,
    wait: Duration,
}

impl Agent {
    pub fn new(group: String, wait: Duration, grace: Duration) -> Self {
        Self {
            state: Mutex::new(State::new(grace)),
            changed: Condvar::new(),
            group,
            wait,
        }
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
        let r = self.lock().deny(user);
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
    fn login(&self, user: &str, service: &str, out: &mut UnixStream) -> io::Result<()> {
        let managed = lfs_proto::is_valid_username(user)
            && lfs_proto::is_member(user, &self.group).unwrap_or(true);
        if !managed {
            return write_line(out, &Reply::Unmanaged);
        }
        let now = Instant::now();
        let mut st = self.lock();
        if let Some(left) = st.remaining(user, now) {
            return write_line(
                out,
                &Reply::Granted {
                    remaining_secs: left.as_secs(),
                },
            );
        }
        let denials = st.denial_count(user);
        st.add_waiter(user, service, now);
        drop(st);
        eprintln!("{user} is waiting for approval ({service})");

        let res = write_line(
            out,
            &Reply::Pending {
                message: "Waiting for a parent to approve…".into(),
            },
        )
        .and_then(|()| {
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
        self.lock().remove_waiter(user);
        res
    }

    fn handle(&self, stream: UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut out = stream.try_clone()?;
        let Some(req) = read_line::<_, Request>(&mut BufReader::new(stream))? else {
            return Ok(());
        };
        match req {
            Request::Login { user, service, .. } => self.login(&user, &service, &mut out),
            Request::Approve { user, minutes } => {
                write_line(&mut out, &self.approve(&user, minutes))
            }
            Request::Deny { user } => write_line(&mut out, &self.deny(&user)),
            Request::Revoke { user } => write_line(&mut out, &self.revoke(&user)),
            Request::Status => write_line(&mut out, &self.status()),
        }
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

fn bind_socket(path: &str) -> io::Result<UnixListener> {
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
    // Only root may talk to the agent: the PAM module runs as root, and
    // approving from the command line needs sudo.
    fs::set_permissions(p, fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

pub fn run(opts: Options) -> io::Result<()> {
    let agent = Arc::new(Agent::new(opts.group.clone(), opts.wait, opts.grace));
    let listener = bind_socket(&opts.socket)?;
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
    thread::spawn(move || loop {
        let actions = a.lock().tick(Instant::now());
        for act in actions {
            match &act {
                Action::Warn { user, secs_left } => enforce::warn(user, *secs_left),
                Action::Lock { user } => enforce::lock(user),
                Action::Terminate { user } => enforce::terminate(user),
            }
        }
        thread::sleep(Duration::from_secs(1));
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
