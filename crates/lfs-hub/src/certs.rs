//! The hub's own certificate authority (CA) and HTTPS certificate.
//!
//! On first start the hub creates a CA and keeps it in its state folder.
//! On every start it issues a fresh HTTPS certificate from that CA, naming
//! `lfs-hub` (checked by agents), the machine's host name and its current
//! addresses (for parents' browsers). Parents install the CA certificate on
//! their phones once; agents learn it when they pair.

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use std::fs;
use std::io;
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use time::{Duration, OffsetDateTime};

pub struct HubTls {
    pub ca_der: Vec<u8>,
    pub ca_fingerprint: String,
    /// HTTPS certificate followed by the CA certificate, PEM.
    pub chain_pem: String,
    pub key_pem: String,
}

fn err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn write_new(path: &Path, data: &str, mode: u32) -> io::Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    f.write_all(data.as_bytes())?;
    f.sync_all()
}

fn new_ca() -> Result<(String, String), rcgen::Error> {
    let mut p = CertificateParams::new(Vec::<String>::new())?;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    let host = hostname();
    p.distinguished_name
        .push(DnType::CommonName, format!("Family Safety hub CA ({host})"));
    p.distinguished_name
        .push(DnType::OrganizationName, "Linux Family Safety");
    p.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let now = OffsetDateTime::now_utc();
    p.not_before = now - Duration::days(1);
    p.not_after = now + Duration::days(20 * 365);
    let key = KeyPair::generate()?;
    let cert = p.self_signed(&key)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// Load the CA from `dir`, creating it on first run, and issue an HTTPS
/// certificate for `names` and `ips` (plus `lfs-hub` and `localhost`).
pub fn load_or_create(dir: &Path, names: &[String], ips: &[IpAddr]) -> io::Result<HubTls> {
    let (cert_path, key_path) = (dir.join("ca.crt"), dir.join("ca.key"));
    if !key_path.exists() {
        let (cert_pem, key_pem) = new_ca().map_err(err)?;
        write_new(&key_path, &key_pem, 0o600)?;
        write_new(&cert_path, &cert_pem, 0o644)?;
        tracing::info!(
            "created the hub's certificate authority in {}",
            dir.display()
        );
    }
    let ca_pem = fs::read_to_string(&cert_path)?;
    let ca_key = KeyPair::from_pem(&fs::read_to_string(&key_path)?).map_err(err)?;
    let issuer = Issuer::from_ca_cert_pem(&ca_pem, ca_key).map_err(err)?;
    let ca_der = rustls_pemfile_der(&ca_pem)?;

    let mut sans = vec![lfs_net::HUB_TLS_NAME.to_owned(), "localhost".to_owned()];
    for n in names {
        if !n.is_empty() && !sans.contains(n) {
            sans.push(n.clone());
        }
    }
    let mut p = CertificateParams::new(sans).map_err(err)?;
    for ip in ips.iter().chain([IpAddr::from([127, 0, 0, 1])].iter()) {
        if !p.subject_alt_names.contains(&SanType::IpAddress(*ip)) {
            p.subject_alt_names.push(SanType::IpAddress(*ip));
        }
    }
    p.distinguished_name
        .push(DnType::CommonName, lfs_net::HUB_TLS_NAME);
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.use_authority_key_identifier_extension = true;
    let now = OffsetDateTime::now_utc();
    p.not_before = now - Duration::days(1);
    // Under the 398 days browsers allow, in case a browser applies it to local CAs too.
    // The hub issues a new one on every start, and renews daily (see `main`).
    p.not_after = now + Duration::days(397);
    let key = KeyPair::generate().map_err(err)?;
    let leaf = p.signed_by(&key, &issuer).map_err(err)?;

    Ok(HubTls {
        ca_fingerprint: lfs_net::fingerprint(&ca_der),
        ca_der,
        chain_pem: format!("{}{}", leaf.pem(), ca_pem),
        key_pem: key.serialize_pem(),
    })
}

fn rustls_pemfile_der(pem: &str) -> io::Result<Vec<u8>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    CertificateDer::from_pem_slice(pem.as_bytes())
        .map(|c| c.to_vec())
        .map_err(err)
}

pub fn hostname() -> String {
    nix::unistd::gethostname()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "hub".into())
}

/// This machine's non-loopback addresses.
pub fn local_ips() -> Vec<IpAddr> {
    let mut out = Vec::new();
    if let Ok(addrs) = nix::ifaddrs::getifaddrs() {
        for a in addrs {
            let Some(sa) = a.address else { continue };
            let ip = if let Some(v4) = sa.as_sockaddr_in() {
                IpAddr::V4(v4.ip())
            } else if let Some(v6) = sa.as_sockaddr_in6() {
                IpAddr::V6(v6.ip())
            } else {
                continue;
            };
            let link_local_v6 =
                matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80);
            if !ip.is_loopback() && !link_local_v6 && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_then_reuses_ca() {
        let dir = std::env::temp_dir().join(format!("lfs-hub-certs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let a = load_or_create(&dir, &["myhub".into()], &["192.168.1.5".parse().unwrap()]).unwrap();
        let b = load_or_create(&dir, &[], &[]).unwrap();
        assert_eq!(
            a.ca_fingerprint, b.ca_fingerprint,
            "same CA on the next start"
        );
        assert_ne!(a.key_pem, b.key_pem, "fresh HTTPS key each start");
        assert_eq!(a.chain_pem.matches("BEGIN CERTIFICATE").count(), 2);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(dir.join("ca.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
