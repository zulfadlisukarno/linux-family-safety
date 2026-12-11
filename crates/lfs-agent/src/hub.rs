//! Talking to the hub: ask for time at login, wait for the parent, and keep
//! grants in step with what parents do on the hub.

use crate::config::HubConfig;
use crate::server::Agent;
use crate::state::ASK_TIMEOUT;
use lfs_net::client::{http_status, HubClient};
use lfs_proto::AskStatus;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const SYNC_EVERY: Duration = Duration::from_secs(10);
const LONG_POLL_SECS: u64 = 20;

#[derive(Serialize)]
struct LoginBody<'a> {
    child: &'a str,
    service: &'a str,
}

/// Mirrors the hub's `LoginReply`.
#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HubReply {
    Granted { remaining_secs: i64 },
    Pending { request_id: i64 },
    Denied,
    Cancelled,
    Expired,
    UnknownChild,
}

#[derive(Deserialize)]
struct GrantEntry {
    child: String,
    remaining_secs: i64,
}

/// The hub connection, reloaded when `lfs-agent pair` writes a new config.
pub struct HubLink {
    path: PathBuf,
    current: Mutex<(Option<SystemTime>, Option<HubClient>)>,
    reachable: AtomicBool,
}

impl HubLink {
    pub fn new(path: PathBuf) -> Self {
        let link = Self {
            path,
            current: Mutex::new((None, None)),
            reachable: AtomicBool::new(true),
        };
        link.client();
        link
    }

    /// The client for the current config, if the computer is paired.
    pub fn client(&self) -> Option<HubClient> {
        let mtime = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        let mut cur = self.current.lock().unwrap_or_else(|p| p.into_inner());
        if cur.0 != mtime {
            cur.1 = match HubConfig::load(&self.path) {
                Ok(Some(c)) => match c.client() {
                    Ok(client) => {
                        eprintln!("connected to hub {} as \"{}\"", c.hub, c.name);
                        Some(client)
                    }
                    Err(e) => {
                        eprintln!("{}: {e}", self.path.display());
                        None
                    }
                },
                Ok(None) => None,
                Err(e) => {
                    eprintln!("{}: {e}", self.path.display());
                    None
                }
            };
            cur.0 = mtime;
        }
        cur.1.clone()
    }

    fn note(&self, ok: bool, what: &str, e: Option<&io::Error>) {
        let was = self.reachable.swap(ok, Ordering::Relaxed);
        match (was, ok, e) {
            (true, false, Some(e)) => eprintln!("hub unreachable ({what}): {e}"),
            (false, true, _) => eprintln!("hub reachable again"),
            _ => {}
        }
    }

    pub fn login(&self, client: &HubClient, child: &str, service: &str) -> io::Result<HubReply> {
        let r = client.call(
            "POST",
            "/api/v1/device/login",
            Some(&LoginBody { child, service }),
            Duration::from_secs(10),
        );
        self.note(r.is_ok(), "login", r.as_ref().err());
        r
    }
}

/// Fetch what to do when the hub can't be reached this often.
const OFFLINE_EVERY: u32 = 3;

/// Keep local grants in step with the hub, every few seconds.
pub fn sync_loop(agent: Arc<Agent>, link: Arc<HubLink>) {
    let mut round = 0u32;
    loop {
        if let Some(client) = link.client() {
            if round.is_multiple_of(OFFLINE_EVERY) {
                fetch_offline(&agent, &client);
            }
            round = round.wrapping_add(1);
            report_status(&agent, &client, false);
            report_local_grants(&agent, &client);
            let r: io::Result<Vec<GrantEntry>> = client.call::<(), _>(
                "GET",
                "/api/v1/device/grants",
                None,
                Duration::from_secs(10),
            );
            link.note(r.is_ok(), "sync", r.as_ref().err());
            match r {
                Ok(list) => {
                    let map: HashMap<String, Duration> = list
                        .into_iter()
                        .filter(|g| g.remaining_secs > 0 && lfs_proto::is_valid_username(&g.child))
                        .map(|g| (g.child, Duration::from_secs(g.remaining_secs as u64)))
                        .collect();
                    agent.lock().sync_hub(&map, Instant::now());
                    agent.notify();
                }
                Err(e) if http_status(&e) == Some(401) => {
                    eprintln!(
                        "the hub no longer knows this computer; run 'sudo lfs-agent pair' again"
                    );
                    thread::sleep(Duration::from_secs(60));
                }
                Err(_) => {}
            }
        }
        thread::sleep(SYNC_EVERY);
    }
}

/// Where the installer leaves the boot menu (GRUB) password for the hub.
pub const RECOVERY_PASSWORD_FILE: &str = "/etc/lfs/recovery-password";

#[derive(Serialize)]
struct StatusBody<'a> {
    logged_in: &'a [String],
    clock: u64,
    stopping: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_password: Option<String>,
}

#[derive(Deserialize)]
struct StatusReply {
    now: i64,
    #[serde(default)]
    want_recovery_password: bool,
}

/// Tell the hub who is logged in and what this computer's clock says, so it
/// can warn parents if the computer goes quiet while in use, or its clock is off.
/// `stopping` when the agent shuts down.
pub fn report_status(agent: &Agent, client: &HubClient, stopping: bool) {
    let users = if stopping {
        Vec::new()
    } else {
        crate::enforce::logged_in_children(agent.group())
    };
    let recovery = agent
        .send_recovery_password
        .load(Ordering::Relaxed)
        .then(|| std::fs::read_to_string(RECOVERY_PASSWORD_FILE).ok())
        .flatten()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty());
    let clock = crate::offline::unix_now();
    let r: io::Result<StatusReply> = client.call(
        "POST",
        "/api/v1/device/status",
        Some(&StatusBody {
            logged_in: &users,
            clock,
            stopping,
            recovery_password: recovery.clone(),
        }),
        Duration::from_secs(if stopping { 3 } else { 10 }),
    );
    if let Ok(r) = r {
        if recovery.is_some() {
            eprintln!("gave the hub this computer's boot password");
        }
        agent
            .send_recovery_password
            .store(r.want_recovery_password, Ordering::Relaxed);
        let off = clock as i64 - r.now;
        if off.abs() > 120 {
            eprintln!("this computer's clock is {off} s off the hub's");
        }
    }
}

/// Keep the hub's rules for when it can't be reached.
fn fetch_offline(agent: &Agent, client: &HubClient) {
    let r: io::Result<crate::offline::Settings> = client.call::<(), _>(
        "GET",
        "/api/v1/device/offline",
        None,
        Duration::from_secs(10),
    );
    match r {
        Ok(s) if lfs_net::totp::from_base32(&s.code_secret).is_some() => agent.offline.update(s),
        Ok(_) => eprintln!("the hub sent a bad parent code secret"),
        // An older hub without parent codes, or unreachable: keep what we have.
        Err(_) => {}
    }
}

#[derive(Serialize)]
struct LocalGrantBody<'a> {
    child: &'a str,
    remaining_secs: u64,
}

/// Tell the hub about time a parent approved on this computer (while the hub
/// was out of reach), so parents see it there and can end it. From then on
/// the hub's time is the one that counts.
fn report_local_grants(agent: &Agent, client: &HubClient) {
    let local = agent.lock().local_grants(Instant::now());
    for (user, left) in local {
        let r: io::Result<HubReply> = client.call(
            "POST",
            "/api/v1/device/local-grant",
            Some(&LocalGrantBody {
                child: &user,
                remaining_secs: left.as_secs().max(1),
            }),
            Duration::from_secs(10),
        );
        match r {
            Ok(HubReply::Granted { remaining_secs }) => {
                eprintln!("told the hub about {user}'s time approved here");
                agent.lock().set_hub_grant(
                    &user,
                    Duration::from_secs(remaining_secs.max(1) as u64),
                    Instant::now(),
                );
            }
            Ok(HubReply::UnknownChild) => {} // stays local; the hub doesn't know this child
            Ok(other) => eprintln!("reporting {user}'s time: unexpected answer {other:?}"),
            Err(_) => return, // try again at the next sync
        }
    }
}

/// Tell the hub the child stopped waiting, in the background.
pub fn cancel_request(client: HubClient, request_id: i64) {
    thread::spawn(move || {
        let path = format!("/api/v1/device/requests/{request_id}/cancel");
        let _: io::Result<serde_json::Value> =
            client.call::<(), _>("POST", &path, None, Duration::from_secs(5));
    });
}

/// Wait in the background for the parent's answer to `request_id` and put it
/// into the agent's state. Stops when `stop` is set.
pub fn wait_for_answer(
    agent: Arc<Agent>,
    client: HubClient,
    user: String,
    request_id: i64,
    stop: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        poll_answer(&agent, &client, &user, request_id, || {
            !stop.load(Ordering::Relaxed)
        });
    });
}

/// Long-poll the hub for the answer to `request_id` while `keep_going()`.
/// Returns whether the request was answered.
fn poll_answer(
    agent: &Agent,
    client: &HubClient,
    user: &str,
    request_id: i64,
    keep_going: impl Fn() -> bool,
) -> bool {
    let path = format!("/api/v1/device/requests/{request_id}?wait={LONG_POLL_SECS}");
    while keep_going() {
        let r: io::Result<HubReply> =
            client.call::<(), _>("GET", &path, None, Duration::from_secs(LONG_POLL_SECS + 10));
        match r {
            Ok(HubReply::Granted { remaining_secs }) => {
                agent.lock().hub_approved(
                    user,
                    Duration::from_secs(remaining_secs.max(1) as u64),
                    Instant::now(),
                );
                agent.notify();
                return true;
            }
            Ok(HubReply::Denied) => {
                let _ = agent.lock().deny(user, Instant::now());
                agent.notify();
                return true;
            }
            Ok(HubReply::Pending { .. }) => {}
            Ok(other) => {
                eprintln!("request for {user} ended on the hub: {other:?}");
                return false;
            }
            Err(e) if http_status(&e) == Some(404) => return false,
            Err(e) => {
                eprintln!("waiting for the hub: {e}");
                thread::sleep(Duration::from_secs(2));
            }
        }
    }
    false
}

#[derive(Serialize)]
struct MoreBody<'a> {
    child: &'a str,
    minutes: u32,
}

/// Send the child's request for more time to the hub and wait for the
/// answer in the background. Returns an error if the hub can't take it.
pub fn ask_more(
    agent: Arc<Agent>,
    link: &HubLink,
    client: HubClient,
    user: String,
    minutes: u32,
) -> io::Result<()> {
    let r: io::Result<HubReply> = client.call(
        "POST",
        "/api/v1/device/more",
        Some(&MoreBody {
            child: &user,
            minutes,
        }),
        Duration::from_secs(10),
    );
    link.note(r.is_ok(), "ask for more time", r.as_ref().err());
    let id = match r? {
        HubReply::Pending { request_id } => request_id,
        HubReply::UnknownChild => {
            return Err(io::Error::other(
                "Ask a parent to add you in Family Safety first.",
            ))
        }
        other => return Err(io::Error::other(format!("unexpected answer {other:?}"))),
    };
    eprintln!("{user} asks for {minutes} more minutes (hub request {id})");
    thread::spawn(move || {
        let deadline = Instant::now() + ASK_TIMEOUT;
        if !poll_answer(&agent, &client, &user, id, || Instant::now() < deadline) {
            cancel_request(client, id);
            agent
                .lock()
                .answer_ask(&user, AskStatus::NoAnswer, Instant::now());
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hub_replies() {
        let r: HubReply = serde_json::from_str(r#"{"status":"pending","request_id":7}"#).unwrap();
        assert_eq!(r, HubReply::Pending { request_id: 7 });
        let r: HubReply =
            serde_json::from_str(r#"{"status":"granted","remaining_secs":900}"#).unwrap();
        assert_eq!(
            r,
            HubReply::Granted {
                remaining_secs: 900
            }
        );
        let r: HubReply = serde_json::from_str(r#"{"status":"unknown_child"}"#).unwrap();
        assert_eq!(r, HubReply::UnknownChild);
    }
}
