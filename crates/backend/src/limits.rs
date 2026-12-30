//! Keeps one person from using up the memory that everyone shares. Requests over a limit wait.

use moka::sync::Cache;
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How many answers from GitHub one person can read at the same time.
const REQUESTS_EACH: usize = 10;

/// How many logs can be on their way for all people together.
const DOWNLOADS: usize = 10;

#[derive(Clone)]
pub struct Limits {
    requests: Cache<u64, Arc<Semaphore>>,
    downloads: Arc<Semaphore>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            requests: Cache::builder().time_to_idle(Duration::from_secs(10 * 60)).build(),
            downloads: Arc::new(Semaphore::new(DOWNLOADS)),
        }
    }
}

async fn permit(semaphore: Arc<Semaphore>) -> OwnedSemaphorePermit {
    semaphore.acquire_owned().await.expect("nothing closes it")
}

impl Limits {
    pub async fn request(&self, person: u64) -> OwnedSemaphorePermit {
        let new = || Arc::new(Semaphore::new(REQUESTS_EACH));
        permit(self.requests.get_with(person, new)).await
    }

    pub async fn download(&self) -> OwnedSemaphorePermit {
        permit(self.downloads.clone()).await
    }
}
