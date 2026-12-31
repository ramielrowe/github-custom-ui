//! What the signed-in person can do with an approval. It remembers their teams and the rules of each repo
//! for the length of one request.

use super::{
    is_general, load_rules,
    policy::access_problem,
    read_head,
    rules::{Rule, Rules},
    store::{self, Row},
};
use crate::{
    api::{
        approvals::{
            Approval, ApprovalDecision, ApprovalOutcome, ApprovalRun, ApprovalState, ApprovalStyle,
            Verdict,
        },
        common::{Link, Permission, RepoRef, Sha},
        repo_api::{RepoApi, encode},
        repos::Repo,
        session::ActionName,
    },
    error::{ApiError, ApiResult, ErrorCode},
    sessions::{Account, SignedIn},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{HashMap, hash_map::Entry};

pub struct Viewer {
    person: SignedIn,
    login: Option<String>,
    teams: HashMap<String, bool>,
    rules: HashMap<u64, Option<Result<Rules, String>>>,
}

/// Why someone cannot approve or reject a request.
pub struct Problems {
    pub approve: Option<ApiError>,
    pub reject: Option<ApiError>,
}

impl Problems {
    fn both(error: ApiError) -> Self {
        Self { approve: Some(error.clone()), reject: Some(error) }
    }
}

fn forbidden(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Forbidden, message)
}

/// Reads one of the words that the database keeps.
pub fn word<T: DeserializeOwned>(text: &str) -> ApiResult<T> {
    serde_json::from_value(Value::from(text)).map_err(ApiError::internal)
}

pub fn not_waiting() -> ApiError {
    ApiError::new(ErrorCode::Conflict, "This request is not waiting any more")
}

impl Viewer {
    pub fn new(person: SignedIn) -> Self {
        Self { person, login: None, teams: HashMap::new(), rules: HashMap::new() }
    }

    /// The name that the person has now. The one from signing in can belong to someone else since.
    async fn login(&mut self) -> ApiResult<String> {
        if let Some(login) = &self.login {
            return Ok(login.clone());
        }
        let account: Account = self.person.get("/user").await?;
        if account.id != self.person.person.id {
            return Err(ApiError::internal("GitHub says that the token is someone else's"));
        }
        Ok(self.login.insert(account.login).clone())
    }

    async fn is_in_team(&mut self, team: &str) -> ApiResult<bool> {
        #[derive(Deserialize)]
        struct Membership {
            /// Also `pending`, before the person accepts an invitation.
            state: String,
        }
        if let Some(known) = self.teams.get(team) {
            return Ok(*known);
        }
        let login = self.login().await?;
        let organization = &*self.person.state.settings.organization;
        let path = format!("/orgs/{organization}/teams/{team}/memberships/{}", encode(&login));
        let is_member = match self.person.get::<Membership>(&path).await {
            Ok(membership) => membership.state == "active",
            Err(error) if matches!(error.code, ErrorCode::NotFound | ErrorCode::Forbidden) => false,
            Err(error) => return Err(error),
        };
        self.teams.insert(team.to_owned(), is_member);
        Ok(is_member)
    }

    /// The rule for a request as it is on the default branch now, or why there is none.
    pub async fn rule(
        &mut self,
        api: &RepoApi,
        repo: &Repo,
        environment: &str,
    ) -> ApiResult<Result<Rule, ApiError>> {
        let rules = match self.rules.entry(repo.id) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(place) => {
                place.insert(match read_head(api, &repo.default_branch).await {
                    Ok(Some(head)) => load_rules(api, &head).await?,
                    Ok(None) => None,
                    Err(error) if is_general(&error) => return Err(error),
                    Err(_) => Some(Err("The rules of this repo cannot be read now".into())),
                })
            }
        };
        let rules = match rules {
            Some(Err(mistake)) => return Ok(Err(ApiError::new(ErrorCode::Conflict, &*mistake))),
            Some(Ok(rules)) => Some(rules),
            None => None,
        };
        let rule = rules.and_then(|rules| rules.find(environment)).cloned();
        Ok(rule.ok_or_else(|| {
            let message =
                format!("The repo's rules do not say any more who approves {environment}");
            ApiError::new(ErrorCode::Conflict, message)
        }))
    }

    pub async fn problems(&mut self, api: &RepoApi, repo: &Repo, row: &Row) -> ApiResult<Problems> {
        if row.state != "requested" {
            return Ok(Problems::both(not_waiting()));
        }
        let rule = match self.rule(api, repo, &row.environment).await? {
            Ok(rule) => rule,
            Err(error) => return Ok(Problems::both(error)),
        };
        let mut is_approver = false;
        for team in &rule.approvers {
            is_approver = is_approver || self.is_in_team(team).await?;
        }
        if !is_approver {
            let teams: Vec<_> = rule.approvers.iter().map(|team| &**team).collect();
            let message = format!("Only members of {} can answer this", teams.join(", "));
            return Ok(Problems::both(forbidden(message)));
        }
        let is_own = u64::try_from(row.requested_by_id) == Ok(self.person.person.id);
        let own = (is_own && !rule.allow_self_approval)
            .then(|| forbidden("You cannot approve your own request for this environment"));
        let access = |action| access_problem(api, repo, action).map(forbidden);
        // The approver starts the workflow, and GitHub asks for write access then.
        let approve = own.or_else(|| access(ActionName::ApprovalApprove));
        let withdraw =
            is_own.then(|| forbidden("This is your own request, so withdraw it instead"));
        let reject = withdraw.or_else(|| access(ActionName::ApprovalReject));
        Ok(Problems { approve, reject })
    }

    pub fn cancel_problem(&self, row: &Row) -> Option<ApiError> {
        let disabled = &self.person.state.settings.disabled_actions;
        if row.state != "requested" {
            Some(not_waiting())
        } else if u64::try_from(row.requested_by_id) != Ok(self.person.person.id) {
            Some(forbidden("Only the person who asked can withdraw this"))
        } else if disabled.contains(&ActionName::ApprovalCancel) {
            Some(forbidden("This is switched off here"))
        } else {
            None
        }
    }

    pub async fn describe(&mut self, repo: &Repo, row: Row) -> ApiResult<Approval> {
        let api = RepoApi::new(self.person.clone(), repo.owner.clone(), repo.name.clone())?;
        let problems = self.problems(&api, repo, &row).await?;
        let cancel = self.cancel_problem(&row);
        let permission = |problem: Option<ApiError>| Permission::unless(problem.map(|e| e.message));

        let state: ApprovalState = word(&row.state)?;
        let outcome = row.outcome.as_deref().map(word::<ApprovalOutcome>).transpose()?;
        let unchecked = outcome == Some(ApprovalOutcome::Success) && row.checked_at.is_none();
        let verdict = match state {
            ApprovalState::Requested | ApprovalState::Cancelled => None,
            ApprovalState::Rejected => Some(Verdict::Rejected),
            _ => Some(Verdict::Approved),
        };
        let decision = verdict.zip(row.decided_at).map(|(verdict, at)| ApprovalDecision {
            verdict,
            by: row.decided_by(),
            at,
            comment: row.decision_comment.clone(),
        });
        let deployed_sha = if state == ApprovalState::Requested {
            store::last_deployed(&self.person.state.database, row.repo_id, &row.environment).await?
        } else {
            None
        };
        let web = &self.person.state.github.urls.web;
        let run = row.run_id.and_then(|id| {
            let url = format!("{web}/{}/actions/runs/{id}", api.repo.full_name());
            Some(ApprovalRun { id: id.try_into().ok()?, url: Link::new(&url)? })
        });
        Ok(Approval {
            id: row.id.to_string(),
            repo: RepoRef { owner: repo.owner.clone(), name: repo.name.clone() },
            requested_by: row.requested_by(),
            environment: row.environment,
            style: ApprovalStyle::AppRun,
            sha: Sha::try_from(row.sha).map_err(ApiError::internal)?,
            state,
            outcome,
            warning: unchecked.then(|| {
                "This deployment never checked its approval, so it would have run without one"
                    .into()
            }),
            deployed_sha: deployed_sha
                .map(Sha::try_from)
                .transpose()
                .map_err(ApiError::internal)?,
            comment: row.comment,
            requested_at: row.requested_at,
            updated_at: row.updated_at,
            decisions: decision.into_iter().collect(),
            run,
            pull_request: None,
            can_approve: permission(problems.approve),
            can_reject: permission(problems.reject),
            can_cancel: permission(cancel),
        })
    }
}
