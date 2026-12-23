use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;

#[derive(Parser)]
#[command(
    name = "braidd",
    version,
    about = "The Braid daemon. Usually started by `braid open`."
)]
struct Args {
    /// Port on 127.0.0.1
    #[arg(long, default_value_t = 7471)]
    port: u16,
    /// Also accept the UI dev server's origin (http://localhost:5173)
    #[arg(long)]
    dev: bool,
}

/// Re-reads every workspace this often, so the 24-hour window slides and
/// anything the watcher missed is caught.
const REFRESH_EVERY: Duration = Duration::from_secs(600);

#[tokio::main]
async fn main() -> ExitCode {
    let level = match std::env::var("BRAID_LOG").as_deref() {
        Ok("debug") => tracing::Level::DEBUG,
        Ok("warn") => tracing::Level::WARN,
        _ => tracing::Level::INFO,
    };
    use std::io::IsTerminal;
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("braidd: {e:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> anyhow::Result<()> {
    let home = braid_ws::braid_home()?;
    std::fs::create_dir_all(&home)?;
    let token = braidd::token::load_or_create(&home)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port))
        .await
        .map_err(|e| {
            anyhow::anyhow!(
                "can't listen on 127.0.0.1:{}: {e}. Is braidd already running? Try `braid open`.",
                args.port
            )
        })?;
    let git = tokio::task::spawn_blocking(braid_git::version::check).await?;
    match (&git.problem, &git.version) {
        (Some(why), _) => tracing::warn!("{why}"),
        (None, version) => tracing::info!(version, "git"),
    }
    let app = Arc::new(braidd::AppState::new(home, token, args.port, args.dev));
    app.load_registry().await;
    tracing::info!(port = args.port, "serving on 127.0.0.1");

    let refresher = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(REFRESH_EVERY);
        tick.tick().await;
        loop {
            tick.tick().await;
            refresher.refresh_all().await;
        }
    });

    braidd::repo::fetch::watch(app.clone());

    braidd::serve(listener, app).await?;
    tracing::info!("stopped");
    Ok(())
}
