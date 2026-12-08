use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};

use super::{FakeRequests, FakeService, listen, lock, serve};

pub const BUCKET_NAME: &str = "tenbox-test";

#[derive(Clone)]
pub struct FakeBucket {
    pub url: String,
    objects: Arc<Mutex<BTreeSet<String>>>,
}

impl FakeBucket {
    pub async fn start(requests: &FakeRequests) -> io::Result<Self> {
        let (listener, address) = listen().await?;
        let url = format!("http://{address}/{BUCKET_NAME}");
        let objects = Arc::new(Mutex::new(BTreeSet::new()));
        let app = Router::new().fallback(answer).with_state(objects.clone());
        let app = requests.record(app, FakeService::Bucket);
        tokio::spawn(serve(listener, app, FakeService::Bucket));
        Ok(Self { url, objects })
    }

    pub fn put(&self, key: &str) {
        lock(&self.objects).insert(key.to_owned());
    }

    pub fn has(&self, key: &str) -> bool {
        lock(&self.objects).contains(key)
    }
}

async fn answer(
    State(objects): State<Arc<Mutex<BTreeSet<String>>>>,
    method: Method,
    uri: Uri,
) -> StatusCode {
    let prefix = format!("/{BUCKET_NAME}/");
    let Some(key) = uri.path().strip_prefix(&prefix) else {
        return StatusCode::NOT_FOUND;
    };
    let mut objects = lock(&objects);
    match method {
        Method::HEAD if objects.contains(key) => StatusCode::OK,
        Method::HEAD => StatusCode::NOT_FOUND,
        Method::DELETE => {
            objects.remove(key);
            StatusCode::NO_CONTENT
        }
        _ => StatusCode::METHOD_NOT_ALLOWED,
    }
}
