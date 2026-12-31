//! Approvals that this app keeps. Someone asks for a deployment, someone else approves it, and that
//! starts the deploy workflow as the approver. The deploy job then asks `check` whether its run was
//! approved.
//!
//! A repo's rules are in a file on its default branch.

pub mod check;
pub mod policy;
pub mod rules;
pub mod store;
pub mod viewer;

use crate::{
    AppState,
    api::{
        common::{Name, RepoRef},
        repo_api::RepoApi,
        signals::ChangeSignal,
        workflows::read_file,
    },
    error::ApiResult,
    live::{self, Change},
};
use rules::Rules;
use store::Row;

/// Reads a repo's rules. Gives none if it has no such file, and a sentence for people if the file has a
/// mistake. Nothing can be approved then.
pub async fn load_rules(api: &RepoApi, branch: &str) -> ApiResult<Option<Result<Rules, String>>> {
    Ok(read_file(api, rules::FILE, branch).await?.map(|text| Rules::parse(&text)))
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
