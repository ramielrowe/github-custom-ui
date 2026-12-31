//! Tells open pages that something changed on GitHub.
//!
//! A webhook can reach any copy of the backend, so every change goes through the database to all of
//! them. Each copy then tells the people whose pages are connected to it, if they can see the repo.

use crate::{
    api::{repos::visible_repos, signals::ChangeSignal},
    database::{
        self, Database,
        changes::{self, Event},
    },
    error::{ApiResult, ErrorCode},
    sessions::SignedIn,
};
use chrono::Utc;
use futures_util::{Stream, stream};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, convert::Infallible, time::Duration};
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        watch,
    },
    time::{Instant, Interval, MissedTickBehavior, interval_at, sleep},
};

/// How many changes can wait for a slow connection. After that, its page loads everything again.
const MOST_WAITING: usize = 1024;

/// Someone who loses access to a repo can still learn for this long that something changed there, and
/// someone who gets access hears nothing until then.
const TRUST_REPOS: Duration = Duration::from_secs(10 * 60);

/// How often to check that the person is still signed in.
const CHECK_SESSION_EVERY: Duration = Duration::from_secs(60);

/// The pause after GitHub did not say which repos the person can see.
const RETRY_REPOS_AFTER: Duration = Duration::from_secs(60);

/// The least time between two lists of repos. Otherwise a script that changes many repos would use up
/// the hourly limit of everyone with an open page.
const LOAD_REPOS_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Only people who can see this repo hear about the change. None is for everyone.
    pub repo_id: Option<u64>,
    pub signal: ChangeSignal,
}

impl Change {
    pub fn for_everyone(signal: ChangeSignal) -> Self {
        Self { repo_id: None, signal }
    }
}

/// Tells every copy of the backend about a change.
pub async fn publish(database: &Database, change: &Change) -> database::Result<()> {
    changes::publish(database, &serde_json::to_string(change).expect("plain data")).await
}

/// The connected pages of this copy of the backend.
#[derive(Clone)]
pub struct Live {
    changes: broadcast::Sender<Change>,
    /// Live data from jobs. There can be a lot, and it must not push out the other changes.
    live_data: broadcast::Sender<Change>,
    stopped: watch::Sender<bool>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            changes: broadcast::Sender::new(MOST_WAITING),
            live_data: broadcast::Sender::new(MOST_WAITING),
            stopped: watch::Sender::new(false),
        }
    }
}

impl Live {
    /// Ends all streams, now and later. Otherwise the backend would wait for them when it stops.
    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    fn send(&self, change: Change) {
        let is_live_data = matches!(change.signal, ChangeSignal::LiveData { .. });
        let channel = if is_live_data { &self.live_data } else { &self.changes };
        // Fails when no page is connected.
        let _ = channel.send(change);
    }

    /// Passes on what the database announces, for as long as the backend runs.
    pub async fn listen(self, database: Database) {
        loop {
            let Err(error) = self.receive(&database).await;
            tracing::warn!(%error, "live updates are interrupted, because of the database");
            sleep(Duration::from_secs(2)).await;
        }
    }

    async fn receive(&self, database: &Database) -> database::Result<Infallible> {
        let tell = |event| match event {
            Event::Missed => self.send(Change::for_everyone(ChangeSignal::Refresh)),
            Event::Message(message) => match serde_json::from_str(&message) {
                Ok(change) => self.send(change),
                // A newer version of the backend can know more kinds.
                Err(error) => tracing::warn!(%error, "a change was not understood"),
            },
        };
        changes::listen(database, tell).await
    }

    /// The changes that this person may know about. It ends when they are not signed in any more, or
    /// when the backend stops.
    pub fn follow(&self, person: SignedIn) -> impl Stream<Item = ChangeSignal> + use<> {
        let mut check_session =
            interval_at(Instant::now() + CHECK_SESSION_EVERY, CHECK_SESSION_EVERY);
        check_session.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let follower = Follower {
            changes: self.changes.subscribe(),
            live_data: self.live_data.subscribe(),
            repos: VisibleRepos::Unknown { ask_at: Instant::now() },
            missed: false,
            check_session,
            person,
        };
        stream::unfold((follower, self.stopped.subscribe()), async |(mut follower, mut stopped)| {
            let signal = tokio::select! {
                biased;
                _ = stopped.wait_for(|stopped| *stopped) => None,
                signal = follower.next() => signal,
            };
            Some((signal?, (follower, stopped)))
        })
    }
}

/// The IDs of the repos that a person can see through the app.
enum VisibleRepos {
    Known { ids: HashSet<u64>, loaded_at: Instant },
    Unknown { ask_at: Instant },
}

struct Follower {
    person: SignedIn,
    changes: broadcast::Receiver<Change>,
    live_data: broadcast::Receiver<Change>,
    repos: VisibleRepos,
    /// There were changes while it was unknown which repos the person can see.
    missed: bool,
    check_session: Interval,
}

impl Follower {
    async fn next(&mut self) -> Option<ChangeSignal> {
        loop {
            tokio::select! {
                _ = self.check_session.tick() => {
                    // Trouble also ends the stream. The page connects again and learns more.
                    if !matches!(self.person.is_still_signed_in().await, Ok(true)) {
                        return None;
                    }
                    if self.missed && self.visible_repos().await.ok()?.is_some() {
                        self.missed = false;
                        return Some(ChangeSignal::Refresh);
                    }
                }
                change = self.changes.recv() => {
                    let change = match change {
                        Ok(change) => change,
                        Err(RecvError::Lagged(_)) => Change::for_everyone(ChangeSignal::Refresh),
                        Err(RecvError::Closed) => return None,
                    };
                    let Some(repo_id) = change.repo_id else {
                        // Either their access changed, or we may have missed that it did.
                        self.forget_repos();
                        return Some(change.signal);
                    };
                    match self.visible_repos().await.ok()? {
                        Some(visible) if visible.contains(&repo_id) => return Some(change.signal),
                        Some(_) => {}
                        None => self.missed = true,
                    }
                }
                change = self.live_data.recv() => {
                    let (repo_id, signal) = match change {
                        Ok(Change { repo_id: Some(repo_id), signal }) => (repo_id, signal),
                        // The page may miss the last value of a job. The person's repos are still the same.
                        Ok(_) | Err(RecvError::Lagged(_)) => return Some(ChangeSignal::Refresh),
                        Err(RecvError::Closed) => return None,
                    };
                    match self.visible_repos().await.ok()? {
                        Some(visible) if visible.contains(&repo_id) => return Some(signal),
                        Some(_) => {}
                        None => self.missed = true,
                    }
                }
            }
        }
    }

    fn forget_repos(&mut self) {
        if let VisibleRepos::Known { loaded_at, .. } = self.repos {
            self.repos = VisibleRepos::Unknown { ask_at: loaded_at + LOAD_REPOS_EVERY };
        }
    }

    /// Gives none while it is unknown, and an error if the person is not signed in any more.
    async fn visible_repos(&mut self) -> ApiResult<Option<&HashSet<u64>>> {
        let ask_at = match self.repos {
            VisibleRepos::Known { loaded_at, .. } => loaded_at + TRUST_REPOS,
            VisibleRepos::Unknown { ask_at } => ask_at,
        };
        if Instant::now() >= ask_at {
            self.repos = match visible_repos(&self.person).await {
                Ok(repos) => VisibleRepos::Known {
                    ids: repos.into_keys().collect(),
                    loaded_at: Instant::now(),
                },
                Err(error) if error.code == ErrorCode::NotSignedIn => return Err(error),
                Err(error) => {
                    let wait = error.retry_at.and_then(|at| (at - Utc::now()).to_std().ok());
                    let wait = wait.unwrap_or_default().clamp(RETRY_REPOS_AFTER, TRUST_REPOS);
                    VisibleRepos::Unknown { ask_at: Instant::now() + wait }
                }
            };
        }
        Ok(match &self.repos {
            VisibleRepos::Known { ids, .. } => Some(ids),
            VisibleRepos::Unknown { .. } => None,
        })
    }
}
