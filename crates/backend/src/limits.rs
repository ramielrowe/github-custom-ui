//! Limits how much one person can ask GitHub for at the same time, so that they do not use up the
//! memory that everyone shares. Requests over a limit wait. Answers on their way to the browser do not
//! count.

use moka::sync::Cache;
use std::{sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// How many answers from GitHub one person can read at the same time.
const REQUESTS_EACH: usize = 10;

/// How many logs and files from artifacts one person can download at the same time.
const DOWNLOADS_EACH: usize = 3;

/// How many logs can be on their way for all people together.
const DOWNLOADS: usize = 20;

/// How many files can be read from artifacts for all people together. They can be larger than logs.
const ARTIFACTS: usize = 8;

struct Person {
    requests: Arc<Semaphore>,
    downloads: Arc<Semaphore>,
}

#[derive(Clone)]
pub struct Limits {
    people: Cache<u64, Arc<Person>>,
    downloads: Arc<Semaphore>,
    artifacts: Arc<Semaphore>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            people: Cache::builder().time_to_idle(Duration::from_secs(10 * 60)).build(),
            downloads: Arc::new(Semaphore::new(DOWNLOADS)),
            artifacts: Arc::new(Semaphore::new(ARTIFACTS)),
        }
    }
}

async fn permit(semaphore: &Arc<Semaphore>) -> OwnedSemaphorePermit {
    semaphore.clone().acquire_owned().await.expect("nothing closes it")
}

impl Limits {
    fn person(&self, id: u64) -> Arc<Person> {
        self.people.get_with(id, || {
            Arc::new(Person {
                requests: Arc::new(Semaphore::new(REQUESTS_EACH)),
                downloads: Arc::new(Semaphore::new(DOWNLOADS_EACH)),
            })
        })
    }

    pub async fn request(&self, person: u64) -> OwnedSemaphorePermit {
        permit(&self.person(person).requests).await
    }

    /// The person's own limit comes first, so that nobody can fill the queue for everyone.
    pub async fn download(&self, person: u64) -> [OwnedSemaphorePermit; 2] {
        let own = permit(&self.person(person).downloads).await;
        [own, permit(&self.downloads).await]
    }

    pub async fn artifact(&self, person: u64) -> [OwnedSemaphorePermit; 2] {
        let own = permit(&self.person(person).downloads).await;
        [own, permit(&self.artifacts).await]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn one_person_cannot_block_the_others() {
        let limits = Limits::default();
        let busy: Vec<_> = (0..50).filter_map(|_| limits.download(1).now_or_never()).collect();
        assert_eq!(busy.len(), DOWNLOADS_EACH);
        assert!(limits.download(2).now_or_never().is_some());
        drop(busy);
        assert!(limits.download(1).now_or_never().is_some());
    }
}
