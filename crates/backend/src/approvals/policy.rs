//! How deployments to a repo's environments get approved, and ways around it that the repo leaves open.

use super::{
    Head, is_general, load_rules, read_head,
    rules::{FILE, Rule, Rules, same_environment},
};
use crate::{
    api::{
        approvals::{ApprovalPolicy, ApprovalStyle},
        common::{Permission, Sha},
        repo_api::{RepoApi, encode},
        repos::{Access, Repo},
        session::ActionName,
        workflows::read_blob,
    },
    error::{ApiResult, ErrorCode},
    workflow_file::{self, Deployments, Gap, Start, Target},
};
use futures_util::future::try_join_all;
use moka::sync::Cache;
use serde::Deserialize;
use std::sync::Arc;

/// What workflow files say about deployments, or none for a file that is not understood. The key is the
/// repo and the ID that Git gives to the content, so an entry never gets out of date.
#[derive(Clone)]
pub struct WorkflowFiles(Cache<(u64, String), Arc<Option<Deployments>>>);

impl Default for WorkflowFiles {
    fn default() -> Self {
        Self(Cache::new(2000))
    }
}

/// Which branches can deploy to an environment, as GitHub describes it. Without it, every branch can.
#[derive(Clone, Deserialize)]
pub struct BranchLimit {
    protected_branches: bool,
}

struct Workflow {
    /// Without the folder.
    name: String,
    deployments: Arc<Option<Deployments>>,
}

/// The rules of a repo, and what they rest on.
pub struct RepoPolicy {
    rules: Result<Rules, String>,
    /// None if they could not be read.
    workflows: Option<Vec<Workflow>>,
    branch: String,
    /// What is wrong for every environment.
    warnings: Vec<String>,
}

/// Why this person cannot ask for or approve deployments in a repo, whatever its rules say.
pub fn access_problem(api: &RepoApi, repo: &Repo, action: ActionName) -> Option<String> {
    if api.person.state.settings.disabled_actions.contains(&action) {
        Some("This is switched off here".into())
    } else if repo.archived {
        Some("This repo is archived".into())
    } else if repo.access < Access::Write {
        Some("You need write access to this repo".into())
    } else {
        None
    }
}

/// The warnings only help people, so trouble with them must not break the page.
fn or_nothing<T>(result: ApiResult<T>) -> ApiResult<Option<T>> {
    match result {
        Err(error) if is_general(&error) => Err(error),
        result => Ok(result.ok()),
    }
}

impl RepoPolicy {
    /// Gives none if the repo has no rules, so that nothing needs an approval.
    pub async fn load(api: &RepoApi, repo: &Repo) -> ApiResult<Option<Self>> {
        let branch = repo.default_branch.clone();
        let Some(head) = read_head(api, &branch).await? else { return Ok(None) };
        let Some(rules) = load_rules(api, &head).await? else { return Ok(None) };
        let (workflows, warnings) =
            tokio::join!(load_workflows(api, repo.id, &head), branch_warnings(api, &branch, &head));
        let (workflows, warnings) = (or_nothing(workflows)?, or_nothing(warnings)?);
        let mut warnings = warnings
            .unwrap_or_else(|| vec![format!("The rules for {branch} on GitHub could not be read")]);
        if workflows.is_none() {
            warnings.push("The workflows could not be read".into());
        }
        Ok(Some(Self { rules, workflows, branch, warnings }))
    }

    /// Gives none for an environment that needs no approval.
    pub fn rule(&self, environment: &str) -> Result<Option<&Rule>, String> {
        self.rules.as_ref().map(|rules| rules.find(environment)).map_err(Clone::clone)
    }

    /// Why nobody can deploy with this rule.
    pub fn rule_problem(&self, rule: &Rule) -> Option<String> {
        let mut workflows = self.workflows.as_ref()?.iter();
        let workflow = workflows.find(|workflow| workflow.name == *rule.workflow);
        let Some(workflow) = workflow else {
            return Some(format!(
                "The branch {} has no workflow {}, which {FILE} names",
                self.branch, &*rule.workflow
            ));
        };
        let name = &workflow.name;
        match workflow.deployments.as_ref().as_ref()?.start {
            Start::ByHand => None,
            Start::NotByHand => Some(format!("The workflow {name} cannot be started by hand")),
            Start::NeedsInput(ref input) => {
                Some(format!("The workflow {name} needs a value for {input}, so give it a default"))
            }
        }
    }

    /// Describes one environment for a page. Gives none if it needs no approval.
    pub async fn describe(
        &self,
        api: &RepoApi,
        repo: &Repo,
        environment: &str,
        limit: Option<&BranchLimit>,
    ) -> ApiResult<Option<ApprovalPolicy>> {
        let access = access_problem(api, repo, ActionName::ApprovalRequest);
        let rule = match self.rule(environment) {
            Ok(None) => return Ok(None),
            Ok(Some(rule)) => rule,
            // Without knowing the rules, it has to look like everything needs an approval.
            Err(mistake) => {
                return Ok(Some(ApprovalPolicy {
                    style: ApprovalStyle::AppRun,
                    approver_teams: Vec::new(),
                    allow_self_approval: false,
                    can_request: Permission::unless(Some(mistake)),
                    can_choose_commit: true,
                    warnings: Vec::new(),
                }));
            }
        };
        let mut warnings = self.warnings.clone();
        let warning = or_nothing(self.limit_warning(api, environment, limit).await)?;
        warnings.extend(warning.unwrap_or_else(|| {
            Some(format!("GitHub did not say which branches can deploy to {environment}"))
        }));
        warnings.extend(self.workflow_warnings(environment));
        Ok(Some(ApprovalPolicy {
            style: ApprovalStyle::AppRun,
            approver_teams: rule.approvers.iter().map(|team| team.to_string()).collect(),
            allow_self_approval: rule.allow_self_approval,
            can_request: Permission::unless(access.or_else(|| self.rule_problem(rule))),
            can_choose_commit: true,
            warnings,
        }))
    }

    /// Someone can change a workflow on another branch, and leave out the check there.
    async fn limit_warning(
        &self,
        api: &RepoApi,
        environment: &str,
        limit: Option<&BranchLimit>,
    ) -> ApiResult<Option<String>> {
        #[derive(Deserialize)]
        struct BranchPolicy {
            name: String,
            r#type: Option<String>,
        }
        #[derive(Deserialize)]
        struct BranchPolicies {
            branch_policies: Vec<BranchPolicy>,
        }
        let branch = &self.branch;
        let advice = format!("Allow only {branch} in the environment's settings on GitHub");
        match limit {
            None => return Ok(Some(format!("Every branch can deploy here. {advice}"))),
            Some(limit) if limit.protected_branches => {
                return Ok(Some(format!("Every protected branch can deploy here. {advice}")));
            }
            Some(_) => {}
        }
        let path = format!("/environments/{}/deployment-branch-policies", encode(environment));
        let list = api.get::<BranchPolicies>(&format!("{path}?per_page=100")).await?;
        let is_ours = |policy: &BranchPolicy| {
            policy.name == *branch && policy.r#type.as_deref().is_none_or(|kind| kind == "branch")
        };
        let (ours, others): (Vec<_>, Vec<_>) =
            list.branch_policies.iter().partition(|p| is_ours(p));
        // A pattern such as `ma*` can mean this branch too.
        if ours.is_empty() && !others.iter().any(|policy| policy.name.contains(['*', '?', '['])) {
            return Ok(Some(format!("{branch} cannot deploy here. {advice}")));
        }
        let others: Vec<_> = others.iter().map(|policy| &*policy.name).collect();
        let others = others.join(", ");
        Ok((!others.is_empty()).then(|| format!("Others can deploy here too: {others}. {advice}")))
    }

    fn workflow_warnings(&self, environment: &str) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut elsewhere = Vec::new();
        for Workflow { name, deployments } in self.workflows.iter().flatten() {
            let Some(deployments) = &**deployments else {
                warnings.push(format!("The workflow {name} was not understood"));
                continue;
            };
            for job in &deployments.jobs {
                let where_to = match &job.target {
                    Target::Environment(known) if !same_environment(known, environment) => continue,
                    Target::Environment(_) => "deploys here",
                    Target::Any => "can deploy to any environment",
                };
                let job_name = format!("The job {} in {name}", job.id);
                for gap in &job.gaps {
                    warnings.push(match gap {
                        Gap::OtherRepo => {
                            elsewhere.push(format!("{} in {name}", job.id));
                            continue;
                        }
                        Gap::NoCheck => {
                            format!("{job_name} {where_to} without checking the approval")
                        }
                        Gap::RunsBeforeCheck => {
                            format!("{job_name} runs something before it checks the approval")
                        }
                        Gap::RunsAnyway => {
                            format!("{job_name} has a step that runs even without an approval")
                        }
                        Gap::OtherCommit => {
                            format!("{job_name} does not use the commit that was approved")
                        }
                    });
                }
            }
        }
        // In one line, because shared workflows are common and most of them only build or test.
        if !elsewhere.is_empty() {
            let jobs = elsewhere.join(", ");
            warnings.push(format!("Workflows of other repos were not looked at. Used by: {jobs}"));
        }
        warnings
    }
}

async fn load_workflows(api: &RepoApi, repo_id: u64, head: &Head) -> ApiResult<Vec<Workflow>> {
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        sha: Sha,
        r#type: String,
    }
    let folder = format!("/contents/.github/workflows?ref={}", &*head.commit.sha);
    let entries: Vec<Entry> = match api.get(&folder).await {
        Err(error) if error.code == ErrorCode::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let files = entries.into_iter().filter(|entry| {
        entry.r#type == "file" && [".yml", ".yaml"].iter().any(|end| entry.name.ends_with(end))
    });
    let known = &api.person.state.workflow_files.0;
    let workflows = files.map(|Entry { name, sha, .. }| async move {
        // Listing the folder has shown that the person can read the file.
        let key = (repo_id, sha.to_string());
        if let Some(deployments) = known.get(&key) {
            return Ok(Workflow { name, deployments });
        }
        let Some(text) = or_nothing(read_blob(api, &sha).await)? else {
            return Ok(Workflow { name, deployments: Arc::new(None) });
        };
        let deployments = Arc::new(workflow_file::deployments(&text).ok());
        known.insert(key, deployments.clone());
        ApiResult::Ok(Workflow { name, deployments })
    });
    try_join_all(workflows).await
}

/// Someone who can change the default branch alone can also take the check out of a workflow there.
async fn branch_warnings(api: &RepoApi, branch: &str, head: &Head) -> ApiResult<Vec<String>> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Parameters {
        required_approving_review_count: u64,
        dismiss_stale_reviews_on_push: bool,
        require_last_push_approval: bool,
    }
    #[derive(Deserialize)]
    struct BranchRule {
        r#type: String,
        parameters: Option<Parameters>,
    }
    let path = format!("/rules/branches/{}?per_page=100", encode(branch));
    let rules: Vec<BranchRule> = api.get(&path).await?;
    let rules = rules.into_iter().filter(|rule| rule.r#type == "pull_request");
    let rules: Vec<_> = rules.map(|rule| rule.parameters.unwrap_or_default()).collect();
    let needs_review = rules.iter().any(|rule| rule.required_approving_review_count > 0);
    // GitHub's guide does not say that one of the two is enough.
    let covers_later_pushes = rules.iter().any(|rule| rule.dismiss_stale_reviews_on_push)
        && rules.iter().any(|rule| rule.require_last_push_approval);
    let warning = if needs_review && covers_later_pushes {
        return Ok(Vec::new());
    } else if head.protection.enabled {
        // GitHub shows the details of the older kind of protection only to administrators.
        format!(
            "Check on GitHub that changes to {branch} need a review, also after a later push. It could \
             not be read"
        )
    } else if needs_review {
        format!(
            "Someone can add to a change of {branch} after its review. Dismiss stale approvals, and \
             require approval of the most recent push"
        )
    } else {
        format!("Changes to {branch} need no review, so one person alone can take the check out")
    };
    Ok(vec![warning])
}
