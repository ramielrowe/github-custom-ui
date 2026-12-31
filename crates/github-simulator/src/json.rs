//! Writes state in the form of GitHub's REST API. Only the fields that a client may need are there.

use crate::state::{
    App, Artifact, Attempt, Commit, Delivery, Deployment, DeploymentState, DeploymentStatus,
    Environment, Job, Repo, Role, Run, State, Status, User, Workflow,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use url::form_urlencoded::byte_serialize;

/// GitHub writes times without parts of a second.
fn time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn encode(text: &str) -> String {
    byte_serialize(text.as_bytes()).collect()
}

impl State {
    fn repo_api(&self, repo: &str) -> String {
        format!("{}/repos/{}/{repo}", self.urls.api, self.org.login)
    }

    fn repo_web(&self, repo: &str) -> String {
        format!("{}/{}/{repo}", self.urls.web, self.org.login)
    }

    pub fn user_json(&self, user: &User) -> Value {
        json!({
            "id": user.id,
            "node_id": format!("U_{}", user.id),
            "login": user.login,
            "type": "User",
            "avatar_url": format!("{}/{}.png", self.urls.web, user.login),
            "url": format!("{}/users/{}", self.urls.api, user.login),
            "html_url": format!("{}/{}", self.urls.web, user.login),
        })
    }

    pub fn org_json(&self) -> Value {
        let mut org = self.user_json(&self.org);
        org["type"] = json!("Organization");
        org
    }

    /// Includes a person's permissions when asked on behalf of one.
    pub fn repo_json(&self, repo: &Repo, login: Option<&str>) -> Value {
        let mut value = json!({
            "id": repo.id,
            "node_id": format!("R_{}", repo.id),
            "name": repo.name,
            "full_name": format!("{}/{}", self.org.login, repo.name),
            "owner": self.org_json(),
            "private": repo.private,
            "visibility": if repo.private { "private" } else { "public" },
            "archived": false,
            "disabled": false,
            "fork": false,
            "description": null,
            "default_branch": repo.default_branch,
            "url": self.repo_api(&repo.name),
            "html_url": self.repo_web(&repo.name),
            "created_at": time(repo.created_at),
            "updated_at": time(repo.created_at),
        });
        if let Some(role) = login.and_then(|login| repo.role(login)) {
            value["permissions"] = json!({
                "pull": true,
                "triage": role >= Role::Triage,
                "push": role >= Role::Write,
                "maintain": role >= Role::Maintain,
                "admin": role >= Role::Admin,
            });
        }
        value
    }

    pub fn commit_json(&self, repo: &Repo, commit: &Commit) -> Value {
        let person = json!({
            "name": commit.author.login,
            "email": format!("{}@example.com", commit.author.login),
            "date": time(commit.date),
        });
        let parents: Vec<_> = commit.parent.iter().map(|sha| json!({ "sha": sha })).collect();
        json!({
            "sha": commit.sha,
            "node_id": format!("C_{}", commit.sha),
            "url": format!("{}/commits/{}", self.repo_api(&repo.name), commit.sha),
            "html_url": format!("{}/commit/{}", self.repo_web(&repo.name), commit.sha),
            "commit": { "message": commit.message, "author": person, "committer": person },
            "author": self.user_json(&commit.author),
            "committer": self.user_json(&commit.author),
            "parents": parents,
        })
    }

    pub fn workflow_json(&self, repo: &Repo, workflow: &Workflow) -> Value {
        json!({
            "id": workflow.id,
            "node_id": format!("W_{}", workflow.id),
            "name": workflow.name,
            "path": workflow.path,
            "state": if workflow.enabled { "active" } else { "disabled_manually" },
            "created_at": time(workflow.created_at),
            "updated_at": time(workflow.created_at),
            "url": format!("{}/actions/workflows/{}", self.repo_api(&repo.name), workflow.id),
            "html_url": format!("{}/blob/{}/{}", self.repo_web(&repo.name), repo.default_branch, workflow.path),
        })
    }

    pub fn run_json(&self, run: &Run, attempt: &Attempt) -> Value {
        let url = format!("{}/actions/runs/{}", self.repo_api(&run.repo), run.id);
        let title = match run.event.as_str() {
            "push" => run.commit_message.lines().next().unwrap_or_default(),
            _ => &run.workflow.name,
        };
        let previous =
            (attempt.number > 1).then(|| format!("{url}/attempts/{}", attempt.number - 1));
        json!({
            "id": run.id,
            "node_id": format!("WFR_{}", run.id),
            "name": run.workflow.name,
            "display_title": title,
            "path": run.workflow.path,
            "workflow_id": run.workflow.id,
            "workflow_url": format!("{}/actions/workflows/{}", self.repo_api(&run.repo), run.workflow.id),
            "run_number": run.number,
            "run_attempt": attempt.number,
            "event": run.event,
            "status": attempt.status,
            "conclusion": attempt.conclusion,
            "head_branch": run.branch,
            "head_sha": run.sha,
            "pull_requests": [],
            "actor": self.user_json(&run.started_by),
            "triggering_actor": self.user_json(&attempt.triggered_by),
            "created_at": time(run.created_at),
            "run_started_at": time(attempt.started_at),
            "updated_at": time(attempt.updated_at),
            "html_url": format!("{}/actions/runs/{}", self.repo_web(&run.repo), run.id),
            "jobs_url": format!("{url}/jobs"),
            "logs_url": format!("{url}/logs"),
            "artifacts_url": format!("{url}/artifacts"),
            "cancel_url": format!("{url}/cancel"),
            "rerun_url": format!("{url}/rerun"),
            "previous_attempt_url": previous,
            "repository": self.repo_json(self.repo(&run.repo), None),
            "url": url,
        })
    }

    pub fn job_json(&self, run: &Run, attempt: &Attempt, job: &Job) -> Value {
        let api = self.repo_api(&run.repo);
        let ran = job.steps.iter().any(|step| step.started_at.is_some());
        let steps: Vec<_> = job
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                json!({
                    "number": index + 1,
                    "name": step.name,
                    "status": step.status,
                    "conclusion": step.conclusion,
                    "started_at": step.started_at.map(time),
                    "completed_at": step.completed_at.map(time),
                })
            })
            .collect();
        json!({
            "id": job.id,
            "node_id": format!("CR_{}", job.id),
            "run_id": run.id,
            "run_attempt": attempt.number,
            "run_url": format!("{api}/actions/runs/{}", run.id),
            "url": format!("{api}/actions/jobs/{}", job.id),
            "html_url": format!("{}/actions/runs/{}/job/{}", self.repo_web(&run.repo), run.id, job.id),
            "check_run_url": format!("{api}/check-runs/{}", job.id),
            "name": job.name,
            "workflow_name": run.workflow.name,
            "head_branch": run.branch,
            "head_sha": run.sha,
            "status": job.status,
            "conclusion": job.conclusion,
            "created_at": time(job.created_at),
            "started_at": time(job.started_at),
            "completed_at": job.completed_at.map(time),
            "labels": ["ubuntu-latest"],
            "runner_id": ran.then_some(1),
            "runner_name": ran.then_some("Simulated runner"),
            // A job that waits for a runner has no steps yet.
            "steps": if job.status == Status::Queued { Vec::new() } else { steps },
        })
    }

    pub fn artifact_json(&self, repo: &Repo, artifact: &Artifact) -> Value {
        let url = format!("{}/actions/artifacts/{}", self.repo_api(&repo.name), artifact.id);
        let expires_at = artifact.expires_at();
        json!({
            "id": artifact.id,
            "node_id": format!("A_{}", artifact.id),
            "name": artifact.name,
            "size_in_bytes": artifact.content.len(),
            "archive_download_url": format!("{url}/zip"),
            "url": url,
            "expired": expires_at <= self.now(),
            "created_at": time(artifact.created_at),
            "updated_at": time(artifact.created_at),
            "expires_at": time(expires_at),
            "workflow_run": { "id": artifact.run_id },
        })
    }

    pub fn environment_json(&self, repo: &Repo, environment: &Environment) -> Value {
        let limited = environment.branches.is_some();
        let rule = json!({
            "id": environment.id,
            "node_id": format!("GA_{}", environment.id),
            "type": "branch_policy",
        });
        json!({
            "id": environment.id,
            "node_id": format!("EN_{}", environment.id),
            "name": environment.name,
            "url": format!("{}/environments/{}", self.repo_api(&repo.name), encode(&environment.name)),
            "html_url": format!(
                "{}/deployments/activity_log?environments_filter={}",
                self.repo_web(&repo.name),
                encode(&environment.name),
            ),
            "created_at": time(environment.created_at),
            "updated_at": time(environment.created_at),
            "protection_rules": if limited { vec![rule] } else { Vec::new() },
            "deployment_branch_policy":
                limited.then(|| json!({ "protected_branches": false, "custom_branch_policies": true })),
        })
    }

    pub fn deployment_json(&self, repo: &Repo, deployment: &Deployment) -> Value {
        let api = self.repo_api(&repo.name);
        let updated_at =
            deployment.statuses.last().map_or(deployment.created_at, |status| status.created_at);
        json!({
            "id": deployment.id,
            "node_id": format!("DE_{}", deployment.id),
            "url": format!("{api}/deployments/{}", deployment.id),
            "sha": deployment.sha,
            "ref": deployment.branch,
            "task": deployment.task,
            "payload": deployment.payload,
            "environment": deployment.environment,
            "original_environment": deployment.environment,
            "description": null,
            "creator": self.user_json(&deployment.creator),
            "created_at": time(deployment.created_at),
            "updated_at": time(updated_at),
            "statuses_url": format!("{api}/deployments/{}/statuses", deployment.id),
            "repository_url": api,
        })
    }

    pub fn deployment_status_json(
        &self,
        repo: &Repo,
        deployment: &Deployment,
        status: &DeploymentStatus,
    ) -> Value {
        let api = self.repo_api(&repo.name);
        let web = self.repo_web(&repo.name);
        // It is not certain that GitHub leaves the links out when a later deployment replaces this one.
        let log = if status.state == DeploymentState::Inactive {
            String::new()
        } else {
            format!("{web}/actions/runs/{}/job/{}", deployment.run_id, deployment.job_id)
        };
        json!({
            "id": status.id,
            "node_id": format!("DES_{}", status.id),
            "url": format!("{api}/deployments/{}/statuses/{}", deployment.id, status.id),
            "state": status.state,
            "creator": self.user_json(&deployment.creator),
            "description": "",
            "environment": deployment.environment,
            "environment_url": "",
            "log_url": log,
            "target_url": log,
            "created_at": time(status.created_at),
            "updated_at": time(status.created_at),
            "deployment_url": format!("{api}/deployments/{}", deployment.id),
            "repository_url": api,
        })
    }

    pub fn installation_json(&self, app: &App) -> Value {
        let installation = app.installation.as_ref();
        json!({
            "id": installation.map(|installation| installation.id),
            "account": self.org_json(),
            "app_id": app.id,
            "app_slug": app.slug,
            "client_id": app.client_id,
            "target_id": self.org.id,
            "target_type": "Organization",
            "repository_selection":
                if installation.is_some_and(|each| each.repos.is_some()) { "selected" } else { "all" },
            "permissions": app.permissions,
            "events": app.events,
            "suspended_at": null,
        })
    }

    pub fn app_json(&self, app: &App) -> Value {
        json!({
            "id": app.id,
            "node_id": format!("A_{}", app.id),
            "slug": app.slug,
            "client_id": app.client_id,
            "owner": self.org_json(),
            "name": app.name,
            "description": null,
            "external_url": app.url,
            "html_url": format!("{}/apps/{}", self.urls.web, app.slug),
            "created_at": time(app.created_at),
            "updated_at": time(app.created_at),
            "permissions": app.permissions,
            "events": app.events,
        })
    }

    pub fn delivery_json(&self, delivery: &Delivery) -> Value {
        json!({
            "id": delivery.id,
            "guid": delivery.guid,
            "event": delivery.event,
            "action": delivery.action,
            "delivered_at": time(delivery.delivered_at),
            "redelivery": delivery.redelivery,
            "duration": 0.1,
            "status": if (200..300).contains(&delivery.status_code) { "OK" } else { "Invalid HTTP Response" },
            "status_code": delivery.status_code,
            "installation_id": self.apps[&delivery.app].installation.as_ref().map(|each| each.id),
            "repository_id": null,
        })
    }
}
