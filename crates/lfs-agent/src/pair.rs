//! `sudo lfs-agent pair`: connect this computer to the family's hub.

use crate::config::HubConfig;
use lfs_net::client::{fetch_hub_ca, http_status, HubClient};
use lfs_net::pair_api::{FinishRequest, FinishResponse, StartRequest, StartResponse};
use lfs_net::{b64, fingerprint, normalize_code, short_fingerprint, unb64, Pairing};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

fn ask(prompt: &str) -> io::Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no input"));
    }
    Ok(line.trim().to_owned())
}

/// Add the default port to "host" or "1.2.3.4" (IPv6 must be written "[::1]:8443").
pub fn with_port(addr: &str) -> String {
    let has_port = addr
        .rsplit_once(':')
        .is_some_and(|(h, p)| p.parse::<u16>().is_ok() && (!h.contains(':') || h.ends_with(']')));
    if has_port {
        addr.to_owned()
    } else {
        format!("{addr}:{}", lfs_net::DEFAULT_HTTPS_PORT)
    }
}

struct Found {
    /// The mDNS instance name: one hub, however many addresses it has.
    key: String,
    label: String,
    addr: String,
}

/// The best address to reach a hub at: IPv4 first, then routable IPv6.
/// IPv6 link-local addresses (`fe80::`) only work with an interface scope,
/// which a "host:port" address can't carry, so they are skipped.
fn best_addr(ips: &[std::net::IpAddr], port: u16) -> Option<String> {
    let usable = |ip: &&std::net::IpAddr| match ip {
        std::net::IpAddr::V4(_) => true,
        std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
    };
    let ip = ips.iter().filter(usable).min_by_key(|ip| !ip.is_ipv4())?;
    Some(match ip {
        std::net::IpAddr::V4(_) => format!("{ip}:{port}"),
        std::net::IpAddr::V6(_) => format!("[{ip}]:{port}"),
    })
}

/// Look for hubs announcing themselves on the local network.
fn discover() -> Vec<Found> {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(rx) = daemon.browse(lfs_net::MDNS_SERVICE) else {
        return Vec::new();
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    let mut found: Vec<Found> = Vec::new();
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        let Ok(ev) = rx.recv_timeout(left) else { break };
        if let mdns_sd::ServiceEvent::ServiceResolved(info) = ev {
            // A hub can be resolved several times as its addresses come in
            // (often IPv6 first): keep one entry per hub with its best address.
            let ips: Vec<_> = info
                .get_addresses()
                .iter()
                .map(|a| a.to_ip_addr())
                .collect();
            let Some(addr) = best_addr(&ips, info.get_port()) else {
                continue;
            };
            let key = info.get_fullname().to_owned();
            let full = mdns_sd::instance_name_unescaped(&key);
            let name = full
                .strip_suffix(&format!(".{}", lfs_net::MDNS_SERVICE))
                .unwrap_or(&full)
                .to_owned();
            let entry = Found {
                label: format!("{name} ({addr})"),
                key,
                addr,
            };
            match found.iter_mut().find(|f| f.key == entry.key) {
                Some(f) => *f = entry,
                None => found.push(entry),
            }
        }
    }
    let _ = daemon.shutdown();
    found
}

fn choose_hub(given: Option<String>) -> io::Result<String> {
    if let Some(h) = given {
        return Ok(with_port(&h));
    }
    println!("Looking for the Family Safety hub on your network…");
    let found = discover();
    match found.len() {
        0 => {
            println!("No hub found automatically.");
            let a = ask("Type the hub's address (for example 192.168.1.20): ")?;
            if a.is_empty() {
                return Err(io::Error::other("no hub address"));
            }
            Ok(with_port(&a))
        }
        1 => {
            println!("Found {}", found[0].label);
            Ok(found[0].addr.clone())
        }
        _ => {
            for (i, f) in found.iter().enumerate() {
                println!("  {}. {}", i + 1, f.label);
            }
            let n: usize = ask("Which one? ")?
                .parse()
                .map_err(|_| io::Error::other("not a number"))?;
            found
                .get(n.wrapping_sub(1))
                .map(|f| f.addr.clone())
                .ok_or_else(|| io::Error::other("no such hub"))
        }
    }
}

pub fn run(config_path: &Path, hub: Option<String>, code: Option<String>) -> io::Result<()> {
    if !nix::unistd::geteuid().is_root() {
        return Err(io::Error::other("run this with sudo"));
    }
    let addr = choose_hub(hub)?;
    let ca = fetch_hub_ca(&addr)
        .map_err(|e| io::Error::other(format!("could not connect to {addr}: {e}")))?;
    let fp = fingerprint(&ca);
    println!(
        "The hub's fingerprint is {}. It should match the one on the hub's Computers page.",
        short_fingerprint(&fp)
    );
    let code = match code {
        Some(c) => c,
        None => ask("Pairing code from the hub's Computers page: ")?,
    };
    if normalize_code(&code).len() != 6 {
        return Err(io::Error::other("the code has 6 digits"));
    }

    let client = HubClient::new(&addr, &ca, None)?;
    let (ours, msg) = Pairing::agent(&code);
    let started: StartResponse = client
        .call("POST", "/api/v1/pair/start", Some(&StartRequest { msg: b64(&msg) }), Duration::from_secs(15))
        .map_err(|e| match http_status(&e) {
            Some(404) => io::Error::other("the hub has no pairing code waiting. Press \"Get a pairing code\" on its Computers page."),
            _ => e,
        })?;
    let key = unb64(&started.msg)
        .and_then(|m| ours.finish(&m))
        .ok_or_else(|| io::Error::other("bad answer from the hub"))?;
    let hub_ok = unb64(&started.proof).is_some_and(|p| key.check_hub_proof(&fp, &p));
    if !hub_ok {
        // Either the code was mistyped, or this isn't the parents' hub.
        // Tell the hub anyway (with a proof that will fail) so the try counts there.
        let _: io::Result<FinishResponse> = client.call(
            "POST",
            "/api/v1/pair/finish",
            Some(&FinishRequest {
                session: started.session,
                proof: String::new(),
                hostname: String::new(),
            }),
            Duration::from_secs(15),
        );
        return Err(io::Error::other(
            "wrong code (or that is not your hub). Check the code and try again.",
        ));
    }
    let hostname = nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_default();
    let done: FinishResponse = client.call(
        "POST",
        "/api/v1/pair/finish",
        Some(&FinishRequest {
            session: started.session,
            proof: b64(&key.agent_proof(&fp)),
            hostname,
        }),
        Duration::from_secs(15),
    )?;
    HubConfig {
        hub: addr.clone(),
        ca: b64(&ca),
        token: done.token,
        name: done.name.clone(),
    }
    .save(config_path)?;
    println!("Paired as \"{}\" with the hub at {addr}.", done.name);
    println!("The Family Safety agent picks this up within a few seconds.");
    Ok(())
}

pub fn unpair(config_path: &Path) -> io::Result<()> {
    match std::fs::remove_file(config_path) {
        Ok(()) => {
            println!(
                "This computer is no longer paired. Also remove it on the hub's Computers page."
            );
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("This computer was not paired.");
            Ok(())
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_usable_address() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        assert_eq!(
            best_addr(&[ip("fe80::5054:ff:fe8d:4bd0"), ip("192.168.122.59")], 8443).as_deref(),
            Some("192.168.122.59:8443")
        );
        assert_eq!(best_addr(&[ip("fe80::1")], 8443), None, "link-local only");
        assert_eq!(
            best_addr(&[ip("fe80::1"), ip("fd00::5")], 8443).as_deref(),
            Some("[fd00::5]:8443")
        );
    }

    #[test]
    fn default_port() {
        assert_eq!(with_port("192.168.1.2"), "192.168.1.2:8443");
        assert_eq!(with_port("hub.local"), "hub.local:8443");
        assert_eq!(with_port("hub:9000"), "hub:9000");
        assert_eq!(with_port("[fe80::1]:8443"), "[fe80::1]:8443");
    }
}
