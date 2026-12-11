use axum_server::tls_rustls::RustlsConfig;
use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Linux Family Safety parent hub.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Where the hub keeps its database and certificates.
    #[arg(long, default_value = "/var/lib/lfs-hub")]
    state_dir: PathBuf,
    /// HTTPS address for parents and computers.
    #[arg(long, default_value = "0.0.0.0:8443")]
    https: SocketAddr,
    /// Plain-HTTP address that offers the certificate download and
    /// redirects to HTTPS. Use "off" to disable.
    #[arg(long, default_value = "0.0.0.0:8080")]
    http: String,
    /// Don't announce the hub on the local network (mDNS).
    #[arg(long)]
    no_mdns: bool,
}

#[allow(deprecated)] // ring: see lfs-net's client for why
fn install_crypto() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn tls_identity(dir: &std::path::Path) -> std::io::Result<lfs_hub::certs::HubTls> {
    let host = lfs_hub::certs::hostname();
    let names = vec![host.clone(), format!("{host}.local")];
    lfs_hub::certs::load_or_create(dir, &names, &lfs_hub::certs::local_ips())
}

fn announce(port: u16, fingerprint: &str) -> Option<mdns_sd::ServiceDaemon> {
    let host = lfs_hub::certs::hostname();
    let props = [
        ("fp", lfs_net::short_fingerprint(fingerprint)),
        ("v", "1".to_owned()),
    ];
    let result = mdns_sd::ServiceDaemon::new().and_then(|d| {
        let info = mdns_sd::ServiceInfo::new(
            lfs_net::MDNS_SERVICE,
            &format!("Family Safety on {host}"),
            &format!("{host}.local."),
            "",
            port,
            &props[..],
        )?
        .enable_addr_auto();
        d.register(info)?;
        Ok(d)
    });
    match result {
        Ok(d) => Some(d),
        Err(e) => {
            tracing::warn!("could not announce the hub on the network: {e}");
            None
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    install_crypto();
    let args = Args::parse();
    std::fs::create_dir_all(&args.state_dir)?;

    let tls = tls_identity(&args.state_dir)?;
    tracing::info!(
        "hub certificate fingerprint: {}",
        lfs_net::short_fingerprint(&tls.ca_fingerprint)
    );
    let db_url = format!("sqlite://{}", args.state_dir.join("hub.db").display());
    let db = lfs_hub::db::open(&db_url).await?;
    let mut state = lfs_hub::AppState::new(db, tls.ca_der.clone());
    state.setup_code_file = Some(args.state_dir.join("setup-code"));
    match lfs_hub::push::Pusher::load(&state.db, Box::new(lfs_hub::push::Https::new())).await {
        Ok(p) => state.pusher = Some(std::sync::Arc::new(p)),
        Err(e) => tracing::error!("phone notifications are off: {e}"),
    }
    if let Some(code) = lfs_hub::ensure_setup_code(&state).await? {
        tracing::info!(
            "first run: open https://<this machine>:{}/setup and enter setup code {code}",
            args.https.port()
        );
    }
    tokio::spawn(lfs_hub::housekeeping(state.clone()));

    let rustls =
        RustlsConfig::from_pem(tls.chain_pem.into_bytes(), tls.key_pem.into_bytes()).await?;
    // Re-issue the HTTPS certificate daily: picks up new addresses and keeps it fresh.
    {
        let (rustls, dir) = (rustls.clone(), args.state_dir.clone());
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(24 * 3600));
            tick.tick().await;
            loop {
                tick.tick().await;
                match tls_identity(&dir) {
                    Ok(t) => {
                        if let Err(e) = rustls
                            .reload_from_pem(t.chain_pem.into_bytes(), t.key_pem.into_bytes())
                            .await
                        {
                            tracing::warn!("renewing the HTTPS certificate: {e}");
                        }
                    }
                    Err(e) => tracing::warn!("renewing the HTTPS certificate: {e}"),
                }
            }
        });
    }

    let _mdns = (!args.no_mdns)
        .then(|| announce(args.https.port(), &tls.ca_fingerprint))
        .flatten();

    if args.http != "off" {
        let addr: SocketAddr = args.http.parse()?;
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let app = lfs_hub::http_app(state.clone(), args.https.port());
        tracing::info!("certificate download on http://{addr}/");
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!("http listener: {e}");
            }
        });
    }

    let handle = axum_server::Handle::new();
    {
        let handle = handle.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            handle.graceful_shutdown(Some(Duration::from_secs(5)));
        });
    }
    tracing::info!("lfs-hub listening on https://{}", args.https);
    axum_server::bind_rustls(args.https, rustls)
        .handle(handle)
        .serve(lfs_hub::app(state).into_make_service())
        .await?;
    Ok(())
}
