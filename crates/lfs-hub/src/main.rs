use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;

/// Linux Family Safety parent hub.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address and port to listen on.
    #[arg(long, default_value = "0.0.0.0:8080")]
    listen: SocketAddr,
    /// SQLite database URL.
    #[arg(long, default_value = "sqlite:///var/lib/lfs-hub/hub.db")]
    db: String,
    /// Write the first-run setup code to this file (readable by root only).
    #[arg(long)]
    setup_code_file: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse();
    let db = lfs_hub::db::open(&args.db).await?;
    let mut state = lfs_hub::AppState::new(db);
    state.setup_code_file = args.setup_code_file;
    if let Some(code) = lfs_hub::ensure_setup_code(&state).await? {
        tracing::info!(
            "first run: open http://<this machine>:{}/setup and enter setup code {code}",
            args.listen.port()
        );
    }
    tokio::spawn(lfs_hub::housekeeping(state.clone()));
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    tracing::info!("lfs-hub listening on http://{}", args.listen);
    axum::serve(listener, lfs_hub::app(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
