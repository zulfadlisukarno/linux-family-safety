//! Talking to the hub: ask for time at login, wait for the parent, and keep
//! grants in step with what parents do on the hub.

use crate::config::HubConfig;
use crate::server::Agent;
use lfs_net::client::{http_status, HubClient};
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

/// Keep local grants in step with the hub, every few seconds.
pub fn sync_loop(agent: Arc<Agent>, link: Arc<HubLink>) {
    loop {
        if let Some(client) = link.client() {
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
        let path = format!("/api/v1/device/requests/{request_id}?wait={LONG_POLL_SECS}");
        while !stop.load(Ordering::Relaxed) {
            let r: io::Result<HubReply> =
                client.call::<(), _>("GET", &path, None, Duration::from_secs(LONG_POLL_SECS + 10));
            match r {
                Ok(HubReply::Granted { remaining_secs }) => {
                    agent.lock().set_hub_grant(
                        &user,
                        Duration::from_secs(remaining_secs.max(1) as u64),
                        Instant::now(),
                    );
                    agent.notify();
                    return;
                }
                Ok(HubReply::Denied) => {
                    let _ = agent.lock().deny(&user);
                    agent.notify();
                    return;
                }
                Ok(HubReply::Pending { .. }) => {}
                Ok(other) => {
                    eprintln!("request for {user} ended on the hub: {other:?}");
                    return;
                }
                Err(e) if http_status(&e) == Some(404) => return,
                Err(e) => {
                    eprintln!("waiting for the hub: {e}");
                    thread::sleep(Duration::from_secs(2));
                }
            }
        }
    });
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
