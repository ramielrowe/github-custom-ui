use crate::{Urls, keys::KeyPair};
use axum::body::Bytes;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

pub struct State {
    pub org: User,
    pub urls: Urls,
    pub rate_limit: u64,
    pub clock_offset: TimeDelta,
    pub users: BTreeMap<String, User>,
    /// By login, and whether each has accepted the invitation.
    pub members: BTreeMap<String, bool>,
    /// Team slug to logins, and whether each has accepted the invitation.
    pub teams: BTreeMap<String, BTreeMap<String, bool>>,
    pub repos: BTreeMap<String, Repo>,
    pub runs: BTreeMap<u64, Run>,
    pub apps: BTreeMap<u64, App>,
    pub grants: Vec<Grant>,
    pub sign_in_codes: HashMap<String, SignInCode>,
    pub manifest_codes: HashMap<String, ManifestCode>,
    /// Requests in the current hour, by login.
    pub rate_used: HashMap<String, RateWindow>,
    pub oidc_key: KeyPair,
    /// Oldest first.
    pub deliveries: Vec<Delivery>,
    /// Deliveries that still have to be sent.
    pub outbox: Vec<u64>,
    next_id: u64,
}

impl State {
    pub fn new(org: &str, urls: Urls) -> Self {
        Self {
            org: User { id: 1, login: org.to_owned() },
            urls,
            rate_limit: 5000,
            clock_offset: TimeDelta::zero(),
            users: BTreeMap::new(),
            members: BTreeMap::new(),
            teams: BTreeMap::new(),
            repos: BTreeMap::new(),
            runs: BTreeMap::new(),
            apps: BTreeMap::new(),
            grants: Vec::new(),
            sign_in_codes: HashMap::new(),
            manifest_codes: HashMap::new(),
            rate_used: HashMap::new(),
            oidc_key: KeyPair::generate(),
            deliveries: Vec::new(),
            outbox: Vec::new(),
            next_id: 1000,
        }
    }

    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn last_id(&self) -> u64 {
        self.next_id
    }

    /// Leaves out IDs that were given out before a restart.
    pub fn skip_ids(&mut self, to: u64) {
        self.next_id = self.next_id.max(to);
    }

    pub fn now(&self) -> DateTime<Utc> {
        Utc::now() + self.clock_offset
    }

    pub fn user(&self, login: &str) -> &User {
        self.users.get(login).unwrap_or_else(|| panic!("there is no simulated user {login}"))
    }

    /// Finds a repo like GitHub does, which ignores upper and lower case.
    pub fn find_repo(&self, owner: &str, name: &str) -> Option<&Repo> {
        let same = |repo: &&Repo| repo.name.eq_ignore_ascii_case(name);
        self.repos.values().find(same).filter(|_| owner.eq_ignore_ascii_case(&self.org.login))
    }

    pub fn repo(&self, name: &str) -> &Repo {
        self.repos.get(name).unwrap_or_else(|| panic!("there is no simulated repo {name}"))
    }

    pub fn repo_mut(&mut self, name: &str) -> &mut Repo {
        self.repos.get_mut(name).unwrap_or_else(|| panic!("there is no simulated repo {name}"))
    }

    pub fn run(&self, id: u64) -> &Run {
        self.runs.get(&id).unwrap_or_else(|| panic!("there is no simulated run {id}"))
    }

    pub fn run_mut(&mut self, id: u64) -> &mut Run {
        self.runs.get_mut(&id).unwrap_or_else(|| panic!("there is no simulated run {id}"))
    }
}

/// Random text for tokens, codes and SHAs.
pub fn random_hex(length: usize) -> String {
    let mut text = String::new();
    while text.len() < length {
        text += &Uuid::new_v4().simple().to_string();
    }
    text.truncate(length);
    text
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: u64,
    pub login: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Read,
    Triage,
    Write,
    Maintain,
    Admin,
}

pub struct Repo {
    pub id: u64,
    pub name: String,
    pub private: bool,
    pub default_branch: String,
    pub created_at: DateTime<Utc>,
    /// By login. Anyone can also read a public repo.
    pub access: BTreeMap<String, Role>,
    pub commits: HashMap<String, Commit>,
    /// Branch name to SHA.
    pub branches: BTreeMap<String, String>,
    /// By path.
    pub workflows: BTreeMap<String, Workflow>,
    pub environments: BTreeMap<String, Environment>,
    /// What rulesets say about the default branch, as GitHub describes it.
    pub branch_rules: Vec<Value>,
    /// The older kind of protection for the default branch.
    pub classic_protection: bool,
    /// Oldest first.
    pub deployments: Vec<Deployment>,
    pub artifacts: Vec<Artifact>,
}

impl Repo {
    /// What a person may do here, before the app's own limits.
    pub fn role(&self, login: &str) -> Option<Role> {
        self.access.get(login).copied().or((!self.private).then_some(Role::Read))
    }

    /// GitHub ignores upper and lower case in environment names.
    pub fn environment(&self, name: &str) -> Option<&Environment> {
        self.environments.values().find(|environment| environment.name.eq_ignore_ascii_case(name))
    }

    /// Finds a commit by branch or SHA.
    pub fn commit(&self, reference: &str) -> Option<&Commit> {
        let branch = reference.strip_prefix("refs/heads/").unwrap_or(reference);
        self.commits.get(self.branches.get(branch).map_or(reference, String::as_str))
    }
}

#[derive(Clone)]
pub struct Commit {
    pub sha: String,
    pub parent: Option<String>,
    pub message: String,
    pub author: User,
    pub date: DateTime<Utc>,
    /// Every file in the repo at this commit, by path.
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Workflow {
    pub id: u64,
    pub path: String,
    pub name: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

pub struct Environment {
    pub id: u64,
    pub name: String,
    /// The only branches that can deploy here, or none for any branch.
    pub branches: Option<Vec<String>>,
    pub created_at: DateTime<Utc>,
}

pub struct Artifact {
    pub id: u64,
    pub run_id: u64,
    pub name: String,
    pub content: Bytes,
    /// Otherwise it is one file, which was uploaded with `archive: false`.
    pub zipped: bool,
    /// Every part of it but the first fails to download.
    pub breaks: bool,
    /// How many bytes of it have been sent.
    pub sent: usize,
    pub created_at: DateTime<Utc>,
}

impl Artifact {
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.created_at + TimeDelta::days(90)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    InProgress,
    Completed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub id: u64,
    pub repo: String,
    pub workflow: Workflow,
    pub number: u64,
    pub event: String,
    pub branch: String,
    pub sha: String,
    pub commit_message: String,
    pub started_by: User,
    pub created_at: DateTime<Utc>,
    pub attempts: Vec<Attempt>,
}

impl Run {
    pub fn latest(&self) -> &Attempt {
        self.attempts.last().expect("a run has at least one attempt")
    }

    pub fn latest_mut(&mut self) -> &mut Attempt {
        self.attempts.last_mut().expect("a run has at least one attempt")
    }
}

#[derive(Clone, Debug)]
pub struct Attempt {
    pub number: u64,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub triggered_by: User,
    /// Someone cancelled it, and its jobs have not stopped yet.
    pub cancelling: bool,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub jobs: Vec<Job>,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub environment: Option<String>,
    pub deployment: Option<u64>,
    /// Copied from the attempt before, because it was not run again.
    pub carried: bool,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub created_at: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub steps: Vec<Step>,
    /// GitHub deletes logs after a while, and people can do it too.
    pub log_deleted: bool,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub name: String,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub struct Deployment {
    pub id: u64,
    pub environment: String,
    pub branch: String,
    pub sha: String,
    pub task: String,
    pub payload: Value,
    pub creator: User,
    pub created_at: DateTime<Utc>,
    /// Oldest first.
    pub statuses: Vec<DeploymentStatus>,
    pub run_id: u64,
    pub job_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentState {
    InProgress,
    Success,
    Failure,
    Inactive,
}

#[derive(Clone)]
pub struct DeploymentStatus {
    pub id: u64,
    pub state: DeploymentState,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Read,
    Write,
}

/// A registered GitHub App.
#[derive(Clone, Serialize, Deserialize)]
pub struct App {
    pub id: u64,
    pub slug: String,
    pub name: String,
    pub url: String,
    pub client_id: String,
    pub client_secret: String,
    pub(crate) key: KeyPair,
    pub callback_urls: Vec<String>,
    pub setup_url: Option<String>,
    pub webhook: Webhook,
    pub permissions: BTreeMap<String, Level>,
    pub events: Vec<String>,
    pub created_at: DateTime<Utc>,
    /// None until the organization installs the app.
    pub installation: Option<Installation>,
}

impl App {
    pub fn private_key_pem(&self) -> &str {
        &self.key.private_pem
    }

    pub(crate) fn reaches(&self, repo: &str) -> bool {
        self.installation.as_ref().is_some_and(|installation| {
            installation.repos.as_ref().is_none_or(|names| names.iter().any(|name| name == repo))
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Webhook {
    pub url: String,
    pub secret: String,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Installation {
    pub id: u64,
    /// Repo names, or none for every repo.
    pub repos: Option<Vec<String>>,
}

/// A person's sign-in to an app.
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    pub app: u64,
    pub login: String,
    pub access_token: String,
    pub expires_at: DateTime<Utc>,
    pub refresh_token: String,
    pub refresh_expires_at: DateTime<Utc>,
}

pub struct SignInCode {
    pub app: u64,
    pub login: String,
    pub redirect_uri: String,
    /// The PKCE challenge, when the program sent one.
    pub challenge: Option<String>,
    pub expires_at: DateTime<Utc>,
}

pub struct ManifestCode {
    pub app: u64,
    pub expires_at: DateTime<Utc>,
}

pub struct RateWindow {
    pub used: u64,
    pub resets_at: DateTime<Utc>,
}

/// One webhook that was sent, or is about to be.
#[derive(Clone, Debug)]
pub struct Delivery {
    /// Too large for a JavaScript number, like GitHub's.
    pub id: u64,
    /// Stays the same when it is sent again.
    pub guid: String,
    pub app: u64,
    pub event: String,
    pub action: String,
    pub delivered_at: DateTime<Utc>,
    pub redelivery: bool,
    /// The receiver's answer, or 0 before there is one.
    pub status_code: u16,
    /// The exact text that is sent.
    pub payload: String,
}
