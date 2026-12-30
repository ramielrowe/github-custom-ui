//! Tells open pages that something changed on GitHub.
//!
//! A webhook can reach any copy of the backend, so every change goes through the database to all of
//! them. Each copy then tells the people whose pages are connected to it, if they can see the repo.

use crate::{
    api::signals::ChangeSignal,
    error::{ApiResult, ErrorCode},
    sessions::SignedIn,
};
use chrono::Utc;
use futures_util::{Stream, stream};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, postgres::PgListener};
use std::{collections::HashSet, convert::Infallible, time::Duration};
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        watch,
    },
    time::{Instant, Interval, MissedTickBehavior, interval_at, sleep, timeout},
};

/// The name of the channel in the database.
const CHANNEL: &str = "changes";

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

/// Each copy sends an empty message this often. If none arrives, the connection is dead.
const PING_EVERY: Duration = Duration::from_secs(20);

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
pub async fn publish(database: &PgPool, change: &Change) -> Result<(), sqlx::Error> {
    notify(database, &serde_json::to_string(change).expect("plain data")).await
}

async fn notify(database: &PgPool, message: &str) -> Result<(), sqlx::Error> {
    let query = sqlx::query("select pg_notify($1, $2)").bind(CHANNEL).bind(message);
    query.execute(database).await.map(|_| ())
}

/// The connected pages of this copy of the backend.
#[derive(Clone)]
pub struct Live {
    changes: broadcast::Sender<Change>,
    stopped: watch::Sender<bool>,
}

impl Default for Live {
    fn default() -> Self {
        Self { changes: broadcast::Sender::new(MOST_WAITING), stopped: watch::Sender::new(false) }
    }
}

impl Live {
    /// Ends all streams, now and later. Otherwise the backend would wait for them when it stops.
    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    fn send(&self, change: Change) {
        // Fails when no page is connected.
        let _ = self.changes.send(change);
    }

    /// Passes on what the database announces, for as long as the backend runs.
    pub async fn listen(self, database: PgPool) {
        loop {
            let Err(error) = self.receive(&database).await;
            tracing::warn!(%error, "live updates are interrupted, because of the database");
            sleep(Duration::from_secs(2)).await;
        }
    }

    async fn receive(&self, database: &PgPool) -> Result<Infallible, sqlx::Error> {
        let mut listener = PgListener::connect_with(database).await?;
        listener.listen(CHANNEL).await?;
        // Something may have changed while nobody listened.
        self.send(Change::for_everyone(ChangeSignal::Refresh));

        let listen = async {
            loop {
                let message = timeout(3 * PING_EVERY, listener.try_recv()).await;
                match message.map_err(|_| sqlx::Error::PoolTimedOut)?? {
                    // It lost the connection and has a new one.
                    None => self.send(Change::for_everyone(ChangeSignal::Refresh)),
                    Some(message) if message.payload().is_empty() => {}
                    Some(message) => match serde_json::from_str(message.payload()) {
                        Ok(change) => self.send(change),
                        // A newer version of the backend can know more kinds.
                        Err(error) => tracing::warn!(%error, "a change was not understood"),
                    },
                }
            }
        };
        let ping = async {
            loop {
                sleep(PING_EVERY).await;
                // If the database is really gone, the listener notices.
                if let Err(error) = notify(database, "").await {
                    tracing::warn!(%error, "could not check the connection for live updates");
                }
            }
        };
        tokio::select! {
            result = listen => result,
            () = ping => unreachable!("it never ends"),
        }
    }

    /// The changes that this person may know about. It ends when they are not signed in any more, or
    /// when the backend stops.
    pub fn follow(&self, person: SignedIn) -> impl Stream<Item = ChangeSignal> + use<> {
        let mut check_session =
            interval_at(Instant::now() + CHECK_SESSION_EVERY, CHECK_SESSION_EVERY);
        check_session.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let follower = Follower {
            changes: self.changes.subscribe(),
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
            self.repos = match load_visible_repos(&self.person).await {
                Ok(ids) => VisibleRepos::Known { ids, loaded_at: Instant::now() },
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

/// One list for all repos costs less of the person's hourly limit than a question about each repo.
async fn load_visible_repos(person: &SignedIn) -> ApiResult<HashSet<u64>> {
    #[derive(Deserialize)]
    struct WithId {
        id: u64,
    }
    #[derive(Deserialize)]
    struct Installations {
        installations: Vec<WithId>,
    }
    #[derive(Deserialize)]
    struct Repos {
        repositories: Vec<WithId>,
    }
    const PAGE: usize = 100;

    let mut ids = HashSet::new();
    // The app is private, so there is only the organization's own installation.
    let Installations { installations } = person.get("/user/installations").await?;
    for WithId { id } in installations {
        for page in 1.. {
            let path = format!("/user/installations/{id}/repositories?per_page={PAGE}&page={page}");
            let Repos { repositories } = person.get(&path).await?;
            let is_last = repositories.len() < PAGE;
            ids.extend(repositories.into_iter().map(|repo| repo.id));
            if is_last {
                break;
            }
        }
    }
    Ok(ids)
}
