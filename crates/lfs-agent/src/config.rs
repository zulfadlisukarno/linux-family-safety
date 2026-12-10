//! The agent's link to its hub, saved by `lfs-agent pair` in /etc/lfs/agent.json.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/etc/lfs/agent.json";

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct HubConfig {
    /// "host:port" of the hub.
    pub hub: String,
    /// The hub's CA certificate, DER in base64.
    pub ca: String,
    /// This computer's key.
    pub token: String,
    /// The name the parent gave this computer.
    pub name: String,
}

impl HubConfig {
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        match fs::read(path) {
            Ok(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Write atomically, readable by root only (the key is a secret).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    }

    pub fn client(&self) -> io::Result<lfs_net::client::HubClient> {
        let ca = lfs_net::unb64(&self.ca)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad CA in config"))?;
        lfs_net::client::HubClient::new(&self.hub, &ca, Some(self.token.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("lfs-agent-config-{}", std::process::id()));
        let path = dir.join("agent.json");
        assert_eq!(HubConfig::load(&path).unwrap(), None);
        let c = HubConfig {
            hub: "hub:8443".into(),
            ca: lfs_net::b64(b"ca"),
            token: "t".into(),
            name: "PC".into(),
        };
        c.save(&path).unwrap();
        assert_eq!(HubConfig::load(&path).unwrap(), Some(c.clone()));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        c.save(&path).unwrap(); // overwrite works
        fs::remove_dir_all(dir).unwrap();
    }
}
