//! A small blocking HTTPS client for the agent.
//!
//! The agent makes a handful of JSON calls, so this speaks just enough
//! HTTP/1.1 itself instead of pulling in a full HTTP stack. Every connection
//! checks the hub's certificate against the CA learned during pairing, under
//! the fixed name [`HUB_TLS_NAME`](crate::HUB_TLS_NAME).

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
    StreamOwned,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ring rather than aws-lc-rs: it cross-compiles for the Raspberry Pi hub with
// no extra tools. rustls marks it deprecated only because ring has no
// post-quantum key exchange yet; revisit when moving to aws-lc-rs.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn tls_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

fn hub_name() -> ServerName<'static> {
    ServerName::try_from(crate::HUB_TLS_NAME).expect("valid DNS name")
}

fn connect_tcp(addr: &str, timeout: Duration) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("cannot resolve {addr}"));
    for sa in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&sa, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// A connection to a paired hub.
#[derive(Clone)]
pub struct HubClient {
    addr: String,
    config: Arc<ClientConfig>,
    token: Option<String>,
}

/// An HTTP answer that wasn't 2xx.
#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    pub body: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "hub answered {}: {}",
            self.status,
            self.body.chars().take(200).collect::<String>()
        )
    }
}

impl std::error::Error for HttpError {}

impl HubClient {
    /// `addr` is "host:port". `ca_der` is the hub's CA certificate.
    pub fn new(addr: &str, ca_der: &[u8], token: Option<String>) -> io::Result<Self> {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(ca_der.to_vec()))
            .map_err(tls_err)?;
        let config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(tls_err)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            addr: addr.to_owned(),
            config: Arc::new(config),
            token,
        })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    /// Send a JSON request and decode the JSON answer. `timeout` bounds each
    /// network read, so long polls must pass a timeout longer than the poll.
    pub fn call<B: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<&B>,
        timeout: Duration,
    ) -> io::Result<R> {
        let body = match body {
            Some(b) => serde_json::to_vec(b).map_err(tls_err)?,
            None => Vec::new(),
        };
        let tcp = connect_tcp(&self.addr, Duration::from_secs(5))?;
        tcp.set_read_timeout(Some(timeout))?;
        tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
        let conn = ClientConnection::new(self.config.clone(), hub_name()).map_err(tls_err)?;
        let mut tls = StreamOwned::new(conn, tcp);

        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: lfs-agent\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
            crate::HUB_TLS_NAME,
            body.len()
        );
        if !body.is_empty() {
            req.push_str("Content-Type: application/json\r\n");
        }
        if let Some(t) = &self.token {
            req.push_str(&format!("Authorization: Bearer {t}\r\n"));
        }
        req.push_str("\r\n");
        tls.write_all(req.as_bytes())?;
        tls.write_all(&body)?;
        tls.flush()?;

        let (status, resp) = read_response(BufReader::new(tls))?;
        if !(200..300).contains(&status) {
            return Err(io::Error::other(HttpError {
                status,
                body: String::from_utf8_lossy(&resp).into_owned(),
            }));
        }
        let resp = if resp.is_empty() {
            b"null".to_vec()
        } else {
            resp
        };
        serde_json::from_slice(&resp).map_err(tls_err)
    }
}

/// Status of an [`io::Error`] that came from a non-2xx answer.
pub fn http_status(e: &io::Error) -> Option<u16> {
    e.get_ref()
        .and_then(|e| e.downcast_ref::<HttpError>())
        .map(|e| e.status)
}

fn read_response<R: BufRead>(mut r: R) -> io::Result<(u16, Vec<u8>)> {
    const MAX: usize = 1024 * 1024;
    let mut line = String::new();
    r.read_line(&mut line)?;
    let status: u16 = line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| tls_err(format!("bad status line {line:?}")))?;
    let mut len: Option<usize> = None;
    let mut chunked = false;
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                len = v.parse().ok();
            } else if k.eq_ignore_ascii_case("transfer-encoding")
                && v.eq_ignore_ascii_case("chunked")
            {
                chunked = true;
            }
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            line.clear();
            r.read_line(&mut line)?;
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)
                .map_err(tls_err)?;
            if size == 0 {
                break;
            }
            if body.len() + size > MAX {
                return Err(tls_err("response too large"));
            }
            let start = body.len();
            body.resize(start + size, 0);
            r.read_exact(&mut body[start..])?;
            line.clear();
            r.read_line(&mut line)?; // CRLF after the chunk
        }
    } else if let Some(n) = len {
        if n > MAX {
            return Err(tls_err("response too large"));
        }
        body.resize(n, 0);
        r.read_exact(&mut body)?;
    } else {
        r.take(MAX as u64).read_to_end(&mut body)?;
    }
    Ok((status, body))
}

/// Accepts any certificate but remembers the chain the server sent.
/// Used once, before pairing, to learn the hub's CA.
#[derive(Debug)]
struct Recorder {
    chain: Mutex<Vec<CertificateDer<'static>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Recorder {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let mut c = self.chain.lock().unwrap_or_else(|p| p.into_inner());
        c.clear();
        c.push(end_entity.clone().into_owned());
        c.extend(intermediates.iter().map(|i| i.clone().into_owned()));
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Connect to a hub we don't trust yet and return its CA certificate (DER),
/// after checking that the hub's certificate really was issued by that CA for
/// [`HUB_TLS_NAME`](crate::HUB_TLS_NAME). Pairing then proves the CA belongs
/// to the hub the parent is using.
pub fn fetch_hub_ca(addr: &str) -> io::Result<Vec<u8>> {
    let rec = Arc::new(Recorder {
        chain: Mutex::new(Vec::new()),
        provider: provider(),
    });
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(tls_err)?
        .dangerous()
        .with_custom_certificate_verifier(rec.clone())
        .with_no_client_auth();
    let tcp = connect_tcp(addr, Duration::from_secs(5))?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut conn = ClientConnection::new(Arc::new(config), hub_name()).map_err(tls_err)?;
    let mut tcp = tcp;
    while conn.is_handshaking() {
        conn.complete_io(&mut tcp)?;
    }
    let chain = rec.chain.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let (Some(leaf), Some(ca)) = (chain.first(), chain.last().filter(|_| chain.len() >= 2)) else {
        return Err(tls_err(
            "the hub did not send its CA certificate; is this a Family Safety hub?",
        ));
    };
    let mut roots = RootCertStore::empty();
    roots.add(ca.clone()).map_err(tls_err)?;
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
        .build()
        .map_err(tls_err)?;
    verifier
        .verify_server_cert(
            leaf,
            &chain[1..chain.len() - 1],
            &hub_name(),
            &[],
            UnixTime::now(),
        )
        .map_err(|e| tls_err(format!("the hub's certificate is not valid: {e}")))?;
    Ok(ca.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_responses() {
        let (s, b) = read_response(Cursor::new(
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        ))
        .unwrap();
        assert_eq!((s, b.as_slice()), (200, &b"{}"[..]));
        let (s, b) = read_response(Cursor::new(
            b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n".to_vec(),
        ))
        .unwrap();
        assert_eq!((s, b.as_slice()), (404, &b"abcde"[..]));
        let (_, b) =
            read_response(Cursor::new(b"HTTP/1.1 204 No Content\r\n\r\n".to_vec())).unwrap();
        assert!(b.is_empty());
        assert!(read_response(Cursor::new(b"garbage\r\n\r\n".to_vec())).is_err());
    }

    #[test]
    fn http_error_status() {
        let e = io::Error::other(HttpError {
            status: 401,
            body: "no".into(),
        });
        assert_eq!(http_status(&e), Some(401));
        assert_eq!(http_status(&io::Error::other("x")), None);
    }
}
