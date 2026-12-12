//! Linux Family Safety agent, spike version.
//!
//! Runs as root on the child's computer. It answers the PAM module over a
//! Unix socket, keeps time, and enforces it with logind. In this spike the
//! parent approves through a small web page served by the agent itself;
//! later that moves to the hub.
//!
//! Usage:
//!   lfs-agent run [--socket PATH] [--group NAME] [--listen ADDR] [--key-file PATH]
//!                 [--wait SECONDS] [--grace SECONDS]
//!                 [--config PATH] [--grants-file PATH] [--user-socket PATH]
//!                 [--offline-file PATH]
//!   lfs-agent status | approve USER MINUTES | deny USER | revoke USER   [--socket PATH]
//!   lfs-agent pair [--hub ADDRESS] [--code CODE] | unpair   [--config PATH]

mod config;
mod enforce;
mod hub;
mod offline;
mod pair;
mod server;
mod state;
mod web;

use lfs_proto::{read_line, write_line, Reply, Request};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::time::Duration;

pub struct Options {
    pub socket: String,
    pub user_socket: String,
    pub group: String,
    pub listen: Option<String>,
    pub key_file: String,
    pub wait: Duration,
    pub grace: Duration,
    pub config: String,
    pub grants_file: String,
    pub offline_file: String,
    pub hub: Option<String>,
    pub code: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            socket: lfs_proto::DEFAULT_SOCKET.into(),
            user_socket: lfs_proto::DEFAULT_USER_SOCKET.into(),
            group: lfs_proto::DEFAULT_CHILD_GROUP.into(),
            listen: None,
            key_file: "/etc/lfs/parent.key".into(),
            wait: Duration::from_secs(300),
            grace: Duration::from_secs(60),
            config: config::DEFAULT_PATH.into(),
            grants_file: "/var/lib/lfs-agent/grants.json".into(),
            offline_file: offline::DEFAULT_PATH.into(),
            hub: None,
            code: None,
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  lfs-agent run [--socket PATH] [--group NAME] [--listen ADDR] [--key-file PATH] [--wait SECS] [--grace SECS] [--config PATH] [--grants-file PATH] [--user-socket PATH] [--offline-file PATH]\n  lfs-agent status | approve USER MINUTES | deny USER | revoke USER  [--socket PATH]\n  lfs-agent pair [--hub ADDRESS] [--code CODE] | unpair  [--config PATH]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = Options::default();
    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = std::mem::take(&mut args[i]);
        let mut value = || {
            i += 1;
            args.get_mut(i).map(std::mem::take)
        };
        let secs = |v: Option<String>| {
            v.and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_secs)
        };
        match a.as_str() {
            "--socket" => match value() {
                Some(v) => opts.socket = v,
                None => return usage(),
            },
            "--user-socket" => match value() {
                Some(v) => opts.user_socket = v,
                None => return usage(),
            },
            "--group" => match value() {
                Some(v) => opts.group = v,
                None => return usage(),
            },
            "--listen" => match value() {
                Some(v) => opts.listen = Some(v),
                None => return usage(),
            },
            "--config" => match value() {
                Some(v) => opts.config = v,
                None => return usage(),
            },
            "--grants-file" => match value() {
                Some(v) => opts.grants_file = v,
                None => return usage(),
            },
            "--offline-file" => match value() {
                Some(v) => opts.offline_file = v,
                None => return usage(),
            },
            "--hub" => match value() {
                Some(v) => opts.hub = Some(v),
                None => return usage(),
            },
            "--code" => match value() {
                Some(v) => opts.code = Some(v),
                None => return usage(),
            },
            "--key-file" => match value() {
                Some(v) => opts.key_file = v,
                None => return usage(),
            },
            "--wait" => match secs(value()) {
                Some(d) => opts.wait = d,
                None => return usage(),
            },
            "--grace" => match secs(value()) {
                Some(d) => opts.grace = d,
                None => return usage(),
            },
            _ if a.starts_with("--") => return usage(),
            _ => positional.push(a),
        }
        i += 1;
    }

    let req = match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["run"] => {
            return match server::run(opts) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("lfs-agent: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        ["pair"] | ["unpair"] => {
            let path = std::path::Path::new(&opts.config);
            let r = if positional[0] == "pair" {
                pair::run(path, opts.hub.take(), opts.code.take())
            } else {
                pair::unpair(path)
            };
            return match r {
                Ok(()) => {
                    // Rules and the parent code secret belong to the old pairing.
                    offline::forget(std::path::Path::new(&opts.offline_file));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("lfs-agent: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        ["status"] => Request::Status,
        ["approve", user, minutes] => match minutes.parse() {
            Ok(m) => Request::Approve {
                user: (*user).into(),
                minutes: m,
            },
            Err(_) => return usage(),
        },
        ["deny", user] => Request::Deny {
            user: (*user).into(),
        },
        ["revoke", user] => Request::Revoke {
            user: (*user).into(),
        },
        _ => return usage(),
    };
    let revoking = matches!(req, Request::Revoke { .. });
    match client(&opts.socket, &req) {
        Ok(Reply::Ok) => {
            if revoking && std::path::Path::new(&opts.config).exists() {
                // The hub's time wins: the next sync brings it back.
                eprintln!(
                    "Ended the time on this computer. This computer is paired: if the hub still has time for this child, it comes back within seconds. Press End now in the hub to end it everywhere."
                );
            }
            ExitCode::SUCCESS
        }
        Ok(Reply::Status { pending, grants }) => {
            println!("Waiting for a parent:");
            if pending.is_empty() {
                println!("  (none)");
            }
            for p in pending {
                println!(
                    "  {:<16} via {:<14} waiting {}s",
                    p.user, p.service, p.waiting_secs
                );
            }
            println!("Time left:");
            if grants.is_empty() {
                println!("  (none)");
            }
            for g in grants {
                println!(
                    "  {:<16} {}m {:02}s",
                    g.user,
                    g.remaining_secs / 60,
                    g.remaining_secs % 60
                );
            }
            ExitCode::SUCCESS
        }
        Ok(Reply::Error { message }) => {
            eprintln!("lfs-agent: {message}");
            ExitCode::FAILURE
        }
        Ok(other) => {
            eprintln!("lfs-agent: unexpected reply {other:?}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("lfs-agent: cannot reach agent at {}: {e}", opts.socket);
            ExitCode::FAILURE
        }
    }
}

fn client(socket: &str, req: &Request) -> std::io::Result<Reply> {
    let s = UnixStream::connect(socket)?;
    let mut w = s.try_clone()?;
    write_line(&mut w, req)?;
    read_line(&mut BufReader::new(s))?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "no reply"))
}
