//! Pairing and HTTPS helpers shared by the agent (on the child's computer)
//! and the hub.
//!
//! # Pairing
//!
//! A parent adds a computer on the hub and gets a 6-digit code. On the child's
//! computer an admin runs `sudo lfs-agent pair` and types it. Both sides run
//! SPAKE2 with the code as the password, so:
//!
//! - someone who doesn't know the code gets one guess per attempt, and can't
//!   test codes offline from what they overheard;
//! - the hub proves, with the shared key, which certificate authority (CA) it
//!   uses for HTTPS. The agent then trusts only that CA, so a machine pretending
//!   to be the hub on the network is refused, now and later.
//!
//! After pairing the agent holds a random key that identifies it to the hub.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};

#[cfg(feature = "client")]
pub mod client;
pub mod totp;

/// The name in the hub's HTTPS certificate that agents check, whatever
/// address they reach the hub at (IP addresses at home change).
pub const HUB_TLS_NAME: &str = "lfs-hub";

/// mDNS service type the hub announces.
pub const MDNS_SERVICE: &str = "_lfs-hub._tcp.local.";

/// Default HTTPS port of the hub.
pub const DEFAULT_HTTPS_PORT: u16 = 8443;

const ID_AGENT: &[u8] = b"lfs-agent";
const ID_HUB: &[u8] = b"lfs-hub";

/// SHA-256 fingerprint of a DER certificate, as lowercase hex.
pub fn fingerprint(der: &[u8]) -> String {
    hex(&Sha256::digest(der))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A short, human-checkable form of a fingerprint: "AB12 CD34 EF56".
pub fn short_fingerprint(fp: &str) -> String {
    let up = fp.to_uppercase();
    up.as_bytes()
        .chunks(4)
        .take(3)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn b64(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s.trim())
        .ok()
}

/// One side of a pairing exchange.
pub struct Pairing(Spake2<Ed25519Group>);

/// The key both sides end up with if they used the same code.
pub struct SharedKey(Vec<u8>);

impl Pairing {
    /// Agent side. Returns the state and the message to send to the hub.
    pub fn agent(code: &str) -> (Self, Vec<u8>) {
        let (s, m) = Spake2::<Ed25519Group>::start_a(
            &Password::new(normalize_code(code).as_bytes()),
            &Identity::new(ID_AGENT),
            &Identity::new(ID_HUB),
        );
        (Pairing(s), m)
    }

    /// Hub side.
    pub fn hub(code: &str) -> (Self, Vec<u8>) {
        let (s, m) = Spake2::<Ed25519Group>::start_b(
            &Password::new(normalize_code(code).as_bytes()),
            &Identity::new(ID_AGENT),
            &Identity::new(ID_HUB),
        );
        (Pairing(s), m)
    }

    /// Combine with the other side's message. Fails only on a malformed message;
    /// a wrong code gives a key that won't confirm.
    pub fn finish(self, their_msg: &[u8]) -> Option<SharedKey> {
        self.0.finish(their_msg).ok().map(SharedKey)
    }
}

/// Codes may be typed with spaces or a dash: "123 456", "123-456".
pub fn normalize_code(code: &str) -> String {
    code.chars().filter(char::is_ascii_digit).collect()
}

impl SharedKey {
    fn mac(&self, label: &[u8], data: &[u8]) -> Hmac<Sha256> {
        let mut m =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0).expect("HMAC takes any key length");
        m.update(label);
        m.update(&(data.len() as u64).to_be_bytes());
        m.update(data);
        m
    }

    /// Sent by the hub: binds the hub's CA certificate to the code.
    pub fn hub_proof(&self, ca_fingerprint: &str) -> Vec<u8> {
        self.mac(b"lfs-pair hub-proof v1", ca_fingerprint.as_bytes())
            .finalize()
            .into_bytes()
            .to_vec()
    }

    pub fn check_hub_proof(&self, ca_fingerprint: &str, proof: &[u8]) -> bool {
        self.mac(b"lfs-pair hub-proof v1", ca_fingerprint.as_bytes())
            .verify_slice(proof)
            .is_ok()
    }

    /// Sent by the agent: shows it knew the code too.
    pub fn agent_proof(&self, ca_fingerprint: &str) -> Vec<u8> {
        self.mac(b"lfs-pair agent-proof v1", ca_fingerprint.as_bytes())
            .finalize()
            .into_bytes()
            .to_vec()
    }

    pub fn check_agent_proof(&self, ca_fingerprint: &str, proof: &[u8]) -> bool {
        self.mac(b"lfs-pair agent-proof v1", ca_fingerprint.as_bytes())
            .verify_slice(proof)
            .is_ok()
    }
}

/// Messages of the pairing API (`/api/v1/pair/...`).
pub mod pair_api {
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, Debug)]
    pub struct StartRequest {
        /// Agent's SPAKE2 message, base64.
        pub msg: String,
    }

    #[derive(Serialize, Deserialize, Debug)]
    pub struct StartResponse {
        pub session: String,
        /// Hub's SPAKE2 message, base64.
        pub msg: String,
        /// `hub_proof` over the hub's CA fingerprint, base64.
        pub proof: String,
    }

    #[derive(Serialize, Deserialize, Debug)]
    pub struct FinishRequest {
        pub session: String,
        /// `agent_proof`, base64.
        pub proof: String,
        /// The computer's host name, for the parents' list.
        pub hostname: String,
    }

    #[derive(Serialize, Deserialize, Debug)]
    pub struct FinishResponse {
        /// The key this computer uses from now on.
        pub token: String,
        /// The name the parent gave this computer.
        pub name: String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_code_confirms() {
        let (a, ma) = Pairing::agent("123 456");
        let (h, mh) = Pairing::hub("123-456");
        let ka = a.finish(&mh).unwrap();
        let kh = h.finish(&ma).unwrap();
        let fp = fingerprint(b"ca");
        assert!(ka.check_hub_proof(&fp, &kh.hub_proof(&fp)));
        assert!(kh.check_agent_proof(&fp, &ka.agent_proof(&fp)));
        assert!(
            !ka.check_hub_proof(&fingerprint(b"other ca"), &kh.hub_proof(&fp)),
            "bound to the CA"
        );
        assert!(
            !kh.check_agent_proof(&fp, &kh.hub_proof(&fp)),
            "proofs are not interchangeable"
        );
    }

    #[test]
    fn wrong_code_fails() {
        let (a, ma) = Pairing::agent("123456");
        let (h, mh) = Pairing::hub("123457");
        let ka = a.finish(&mh).unwrap();
        let kh = h.finish(&ma).unwrap();
        let fp = fingerprint(b"ca");
        assert!(!ka.check_hub_proof(&fp, &kh.hub_proof(&fp)));
        assert!(!kh.check_agent_proof(&fp, &ka.agent_proof(&fp)));
    }

    #[test]
    fn helpers() {
        assert_eq!(normalize_code(" 12-34 56 "), "123456");
        assert_eq!(fingerprint(b"").len(), 64);
        assert_eq!(short_fingerprint("ab12cd34ef56aa"), "AB12 CD34 EF56");
        assert_eq!(unb64(&b64(b"hi")).unwrap(), b"hi");
        assert!(unb64("!!").is_none());
    }
}
