mod api;
mod database;
mod options;
mod proxy;
mod records;

use std::process::ExitCode;
use std::sync::Arc;

use axum::Router;
use tokio::net::TcpListener;

use api::Sidecar;
use database::Database;
use proxy::Proxy;
use records::Records;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            tracing::error!("{why}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let o = options::options()?;
    let database = o
        .database
        .as_deref()
        .map(Database::parse)
        .transpose()
        .map_err(|e| e.to_string())?;
    let records = Arc::new(Records::default());
    let proxy = proxy::router(Arc::new(Proxy::new(
        o.project.clone(),
        Arc::clone(&records),
    )));
    let sidecar = api::router(Arc::new(Sidecar::new(records, database)));
    tracing::info!(
        "proxy on {} for {}, sidecar on {}",
        o.proxy_listen,
        o.project,
        o.listen
    );
    tokio::try_join!(serve(&o.proxy_listen, proxy), serve(&o.listen, sidecar))?;
    Ok(())
}

async fn serve(address: &str, router: Router) -> Result<(), String> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|why| format!("listen {address}: {why}"))?;
    axum::serve(listener, router)
        .await
        .map_err(|why| format!("serve {address}: {why}"))
}
