//! Approvals that this app keeps. Someone asks for a deployment, someone else approves it, and that
//! starts the deploy workflow as the approver. The deploy job then asks `check` whether its run was
//! approved.
//!
//! A repo's rules are in a file on its default branch.

pub mod check;
pub mod policy;
pub mod rules;
pub mod viewer;

pub use crate::database::approvals as store;

use crate::{
    AppState,
    api::{
        common::{Name, RepoRef, Sha},
        repo_api::{RepoApi, encode},
        signals::ChangeSignal,
        workflows::read_file,
    },
    error::{ApiError, ApiResult, ErrorCode},
    live::{self, Change},
};
use rules::Rules;
use serde::Deserialize;
use store::Row;

/// The newest commit of a branch.
#[derive(Clone, Deserialize)]
pub struct Head {
    pub commit: Commit,
    #[serde(default)]
    pub protection: Protection,
}

#[derive(Clone, Deserialize)]
pub struct Commit {
    pub sha: Sha,
}

/// The older kind of branch protection, and not rulesets.
#[derive(Clone, Default, Deserialize)]
pub struct Protection {
    #[serde(default)]
    pub enabled: bool,
}

/// Everything about approvals is read at this commit, and not by the name of the branch. Someone could
/// give a tag the same name, and GitHub does not say which one it takes then. Gives none for a repo
/// without commits.
pub async fn read_head(api: &RepoApi, branch: &str) -> ApiResult<Option<Head>> {
    match api.get(&format!("/branches/{}", encode(branch))).await {
        Err(error) if error.code == ErrorCode::NotFound => Ok(None),
        head => head.map(Some),
    }
}

/// Whether everything else that asks GitHub will fail in the same way.
pub fn is_general(error: &ApiError) -> bool {
    matches!(error.code, ErrorCode::RateLimited | ErrorCode::NotSignedIn)
}

/// Reads a repo's rules. Gives none if it has no such file, and a sentence for people if the file has a
/// mistake or cannot be read. Nothing can be approved then.
pub async fn load_rules(api: &RepoApi, head: &Head) -> ApiResult<Option<Result<Rules, String>>> {
    match read_file(api, rules::FILE, &head.commit.sha).await {
        Ok(text) => Ok(text.map(|text| Rules::parse(&text))),
        Err(error) if is_general(&error) => Err(error),
        Err(_) => Ok(Some(Err(format!("The file {} cannot be read", rules::FILE)))),
    }
}

/// Tells open pages that an approval changed. By then it has, so trouble is only logged.
pub async fn announce(state: &AppState, row: &Row) {
    let names = (Name::try_from(row.repo_owner.clone()), Name::try_from(row.repo_name.clone()));
    let ((Ok(owner), Ok(name)), Ok(repo_id)) = (names, row.repo_id.try_into()) else { return };
    let repo = RepoRef { owner, name };
    let signal = ChangeSignal::Approval { repo, approval_id: row.id.to_string() };
    let change = Change { repo_id: Some(repo_id), signal };
    if let Err(error) = live::publish(&state.database, &change).await {
        tracing::warn!(%error, "could not announce a change of an approval");
    }
}
