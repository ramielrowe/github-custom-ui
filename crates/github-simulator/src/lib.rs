//! Stands in for GitHub in tests and local development.
//!
//! It keeps its state in memory, answers HTTP requests like GitHub does, and sends webhooks. Tests
//! set it up and move it along with the methods of [`Simulator`]. Runs never move by themselves.
//!
//! It covers what the backend uses. Anything else answers 501, so a missing part is easy to notice.

mod apps;
mod json;
mod keys;
mod repos;
mod routes;
mod runs;
mod state;
mod webhooks;
mod workflow_file;

pub use apps::{AppInput, Tokens};
pub use repos::{Membership, RepoInput};
pub use state::{App, Conclusion, Delivery, Level, Role, Run, Status, Step};

use chrono::{DateTime, TimeDelta, Utc};
use state::State;
use std::sync::{Arc, Mutex};
use tokio::{net::TcpListener, sync::mpsc};

/// Where a program finds each part of GitHub.
#[derive(Clone, Debug)]
pub struct Urls {
    /// In place of `https://api.github.com`.
    pub api: String,
    /// In place of `https://github.com`.
    pub web: String,
    /// In place of `https://token.actions.githubusercontent.com`.
    pub oidc: String,
    /// Where the API sends clients to download a job's log.
    pub logs: String,
    /// Where the API sends clients to download an artifact.
    pub artifacts: String,
}

impl Urls {
    /// Browsers and programs can need different addresses, for example when a program runs in a
    /// container.
    pub fn new(for_browsers: &str, for_programs: &str) -> Self {
        Self {
            api: format!("{for_programs}/api"),
            web: for_browsers.to_owned(),
            oidc: format!("{for_programs}/oidc"),
            logs: format!("{for_programs}/simulated-logs"),
            artifacts: format!("{for_programs}/simulated-artifacts"),
        }
    }
}

/// A handle to a running simulator. Copies share the same state.
#[derive(Clone)]
pub struct Simulator {
    state: Arc<Mutex<State>>,
    webhooks: mpsc::UnboundedSender<webhooks::Message>,
}

impl Simulator {
    /// Starts on a free local port, for one organization.
    pub async fn start(org: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let base = format!("http://{}", listener.local_addr().expect("a bound address"));
        Self::serve(org, listener, Urls::new(&base, &base))
    }

    /// Serves on a listener that others reach at `urls`.
    pub fn serve(org: &str, listener: TcpListener, urls: Urls) -> Self {
        let state = Arc::new(Mutex::new(State::new(org, urls)));
        let simulator = Self { webhooks: webhooks::spawn_sender(state.clone()), state };
        let router = routes::router(simulator.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        simulator
    }

    pub fn urls(&self) -> Urls {
        self.with(|state| state.urls.clone())
    }

    /// The simulator's own time. Tokens expire by it.
    pub fn now(&self) -> DateTime<Utc> {
        self.with(|state| state.now())
    }

    pub fn advance_time(&self, by: TimeDelta) {
        self.with(|state| state.clock_offset += by);
    }

    /// Requests an hour for each person. GitHub's normal limit is 5,000.
    pub fn set_rate_limit(&self, limit: u64) {
        self.with(|state| state.rate_limit = limit);
    }

    /// Works on the state, then sends the webhooks that this caused.
    fn with<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let result = work(&mut state);
        for id in state.outbox.drain(..) {
            // Fails only while the program is shutting down.
            let _ = self.webhooks.send(webhooks::Message::Send(id));
        }
        result
    }
}
