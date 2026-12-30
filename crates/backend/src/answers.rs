//! Copies of what GitHub answered, so that asking again is free when nothing changed. GitHub does not
//! count a request against the person's rate limit if it can answer "not modified".

use crate::sessions::SessionId;
use axum::body::Bytes;
use moka::sync::Cache;
use std::{sync::Arc, time::Duration};

/// For all people together, in bytes.
const MOST: u64 = 64 * 1024 * 1024;

/// Larger answers are not worth the space.
const LARGEST: usize = 1024 * 1024;

const FORGET_AFTER: Duration = Duration::from_secs(60 * 60);

pub struct Answer {
    /// Without one, there is no copy to ask about.
    pub etag: Option<String>,
    /// The query of the next page.
    pub next: Option<String>,
    pub body: Bytes,
}

/// Each copy belongs to one session, so nobody gets an answer that was meant for someone else.
type Key = (SessionId, String);

#[derive(Clone)]
pub struct Answers(Cache<Key, Arc<Answer>>);

impl Default for Answers {
    fn default() -> Self {
        let size = |key: &Key, answer: &Arc<Answer>| {
            // The rest is about what one entry needs besides its texts.
            u32::try_from(key.1.len() + answer.body.len() + 500).unwrap_or(u32::MAX)
        };
        Self(Cache::builder().max_capacity(MOST).weigher(size).time_to_idle(FORGET_AFTER).build())
    }
}

impl Answers {
    pub fn get(&self, key: &Key) -> Option<Arc<Answer>> {
        self.0.get(key)
    }

    pub fn keep(&self, key: Key, answer: &Arc<Answer>) {
        if answer.etag.is_some() && answer.body.len() <= LARGEST {
            self.0.insert(key, answer.clone());
        }
    }
}
