mod bucket;
mod clickup;
mod github;
mod requests;

use std::io;
use std::net::SocketAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use axum::Router;
use tokio::net::TcpListener;

pub use bucket::{BUCKET_NAME, FakeBucket};
pub use clickup::FakeClickUp;
pub use github::{FakeGithub, INSTALLATION};
pub use requests::{FakeRequest, FakeRequests, FakeService};

async fn listen() -> io::Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    Ok((listener, address))
}

async fn serve(listener: TcpListener, app: Router, service: FakeService) {
    if let Err(error) = axum::serve(listener, app).await {
        tracing::error!(?service, %error, "the fake stopped");
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
