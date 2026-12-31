use crate::{
    Simulator,
    state::{
        Artifact, Attempt, Commit, Conclusion, Deployment, DeploymentState, DeploymentStatus, Job,
        Run, State, Status, Step, User,
    },
    workflow_file::WorkflowFile,
};
use chrono::TimeDelta;
use rawzip::ZipArchiveWriter;
use serde_json::{Value, json};
use std::io::Write;
use uuid::Uuid;

impl Simulator {
    /// Starts a workflow like GitHub's own page does. Gives the run ID.
    pub fn dispatch(&self, repo: &str, path: &str, branch: &str, by: &str) -> u64 {
        self.with(|state| {
            let user = state.user(by).clone();
            let commit = state.repo(repo).commit(branch).expect("the branch exists").clone();
            let file =
                WorkflowFile::parse(path, commit.files.get(path).expect("the workflow exists"));
            state.create_run(repo, path, &file, branch, &commit, &user, "workflow_dispatch")
        })
    }

    pub fn run(&self, id: u64) -> Run {
        self.with(|state| state.run(id).clone())
    }

    /// Runs that have not ended.
    pub fn active_runs(&self) -> Vec<u64> {
        self.with(|state| {
            let active = |run: &&Run| run.latest().status != Status::Completed;
            state.runs.values().filter(active).map(|run| run.id).collect()
        })
    }

    /// Moves a run one step forward: a job starts, or its current step ends. Jobs run one after
    /// another. Gives false when the run was already over.
    pub fn advance(&self, run: u64) -> bool {
        self.with(|state| state.advance(run, Conclusion::Success))
    }

    /// Plays a run to a successful end.
    pub fn finish(&self, run: u64) {
        while self.advance(run) {}
    }

    /// Makes the current step fail, or the first step of the next job. That ends the run.
    pub fn fail(&self, run: u64) {
        self.with(|state| {
            let started =
                state.run(run).latest().jobs.iter().any(|job| job.status == Status::InProgress);
            if !started {
                state.advance(run, Conclusion::Success);
            }
            state.advance(run, Conclusion::Failure);
        });
    }

    /// Deletes the logs of the latest attempt, like GitHub does with old ones.
    pub fn delete_logs(&self, run: u64) {
        self.with(|state| {
            let jobs = &mut state.run_mut(run).latest_mut().jobs;
            jobs.iter_mut().for_each(|job| job.log_deleted = true);
        });
    }

    /// Gives the deployments of a run another task and payload, as if its jobs had made them through the API.
    pub fn describe_deployment(&self, repo: &str, run: u64, task: &str, payload: Value) {
        self.with(|state| {
            let deployments = &mut state.repo_mut(repo).deployments;
            for deployment in deployments.iter_mut().filter(|each| each.run_id == run) {
                deployment.task = task.to_owned();
                deployment.payload = payload.clone();
            }
        });
    }

    /// Uploads files as one artifact, like `actions/upload-artifact` does.
    pub fn add_artifact(&self, run: u64, name: &str, files: &[(&str, &str)]) -> u64 {
        let mut archive = ZipArchiveWriter::new(Vec::new());
        for (path, content) in files {
            let (mut entry, config) = archive.new_file(path).start().expect("a valid path");
            let mut writer = config.wrap(&mut entry);
            writer.write_all(content.as_bytes()).expect("memory can be written");
            let (_, end) = writer.finish().expect("memory can be written");
            entry.finish(end).expect("memory can be written");
        }
        self.add_archive(run, name, archive.finish().expect("memory can be written"))
    }

    /// Uploads an archive with any content, which can also be a bad one.
    pub fn add_archive(&self, run: u64, name: &str, archive: Vec<u8>) -> u64 {
        self.with(|state| state.add_artifact(run, name, archive, true))
    }

    /// Uploads one file as it is, like `actions/upload-artifact` does with `archive: false`. The
    /// artifact gets the name of the file.
    pub fn add_file_artifact(&self, run: u64, file: &str, content: &[u8]) -> u64 {
        self.with(|state| state.add_artifact(run, file, content.to_vec(), false))
    }

    /// From now on, every part of an artifact but the first fails to download.
    pub fn break_artifact(&self, repo: &str, artifact: u64) {
        self.with(|state| {
            let mut artifacts = state.repo_mut(repo).artifacts.iter_mut();
            artifacts.find(|each| each.id == artifact).expect("the artifact exists").breaks = true;
        });
    }

    /// How many bytes of an artifact have been downloaded.
    pub fn artifact_bytes_sent(&self, repo: &str, artifact: u64) -> usize {
        self.with(|state| {
            let mut artifacts = state.repo(repo).artifacts.iter();
            artifacts.find(|each| each.id == artifact).expect("the artifact exists").sent
        })
    }

    /// The token that GitHub gives a running job, so it can prove which run it belongs to.
    pub fn oidc_token(&self, job: u64, audience: &str) -> String {
        self.oidc_token_with(job, audience, json!({}))
    }

    /// Like `oidc_token`, but replaces some claims, to test that they are checked.
    pub fn oidc_token_with(&self, job: u64, audience: &str, replaced: Value) -> String {
        self.with(|state| {
            let mut claims = state.oidc_claims(job, audience);
            for (name, value) in replaced.as_object().expect("an object of claims") {
                claims[name] = value.clone();
            }
            state.oidc_key.sign("simulated", &claims)
        })
    }
}

impl State {
    #[expect(clippy::too_many_arguments, reason = "each one is a fact about the new run")]
    pub fn create_run(
        &mut self,
        repo: &str,
        path: &str,
        file: &WorkflowFile,
        branch: &str,
        commit: &Commit,
        by: &User,
        event: &str,
    ) -> u64 {
        let workflow = self.register_workflow(repo, path, file);
        let id = self.new_id();
        let earlier = self.runs.values().filter(|run| run.workflow.id == workflow.id).count();
        let run = Run {
            id,
            repo: repo.to_owned(),
            workflow,
            number: earlier as u64 + 1,
            event: event.to_owned(),
            branch: branch.to_owned(),
            sha: commit.sha.clone(),
            commit_message: commit.message.clone(),
            started_by: by.clone(),
            created_at: self.now(),
            attempts: Vec::new(),
        };
        self.runs.insert(id, run);
        let jobs = file
            .jobs()
            .into_iter()
            .map(|job| self.new_job(job.name, job.environment, job.steps))
            .collect();
        self.start_attempt(id, by, jobs);
        id
    }

    fn new_job(&mut self, name: String, environment: Option<String>, steps: Vec<String>) -> Job {
        let now = self.now();
        let step = |name| Step {
            name,
            status: Status::Queued,
            conclusion: None,
            started_at: None,
            completed_at: None,
        };
        Job {
            id: self.new_id(),
            name,
            environment,
            deployment: None,
            carried: false,
            status: Status::Queued,
            conclusion: None,
            created_at: now,
            started_at: now,
            completed_at: None,
            log_deleted: false,
            steps: ["Set up job".to_owned()]
                .into_iter()
                .chain(steps)
                .chain(["Complete job".to_owned()])
                .map(step)
                .collect(),
        }
    }

    fn start_attempt(&mut self, id: u64, by: &User, jobs: Vec<Job>) {
        let now = self.now();
        let attempts = &mut self.run_mut(id).attempts;
        attempts.push(Attempt {
            number: attempts.len() as u64 + 1,
            status: Status::Queued,
            conclusion: None,
            triggered_by: by.clone(),
            cancelling: false,
            started_at: now,
            updated_at: now,
            jobs,
        });
        // GitHub does not send this one for a re-run.
        if self.run(id).attempts.len() == 1 {
            self.run_event(id, "requested");
        }
        for job in self.run(id).latest().jobs.clone() {
            if job.status == Status::Queued {
                self.job_event(id, job.id, "queued");
            }
        }
    }

    /// Starts a new attempt with some of the jobs, by position. The others keep their result.
    /// Gives GitHub's complaint when it refuses.
    pub fn rerun(&mut self, id: u64, by: &User, picked: &[usize]) -> Result<(), &'static str> {
        let run = self.run(id);
        if run.latest().status != Status::Completed {
            return Err("This workflow is already running");
        }
        if run.created_at + TimeDelta::days(30) < self.now() {
            return Err(
                "Unable to retry this workflow run because it was created over a month ago",
            );
        }
        if run.attempts.len() > 50 {
            return Err("This workflow run cannot be retried again");
        }
        if picked.is_empty() {
            return Err("This workflow run has no failed jobs");
        }
        let path = run.workflow.path.clone();
        let commit = self.repo(&run.repo).commits[&run.sha].clone();
        let old = run.latest().jobs.clone();
        // The steps come from the file, because a skipped job no longer has them.
        let plans = WorkflowFile::parse(&path, &commit.files[&path]).jobs();
        let jobs = old
            .into_iter()
            .zip(plans)
            .enumerate()
            .map(|(index, (job, plan))| {
                if picked.contains(&index) {
                    self.new_job(plan.name, plan.environment, plan.steps)
                } else {
                    Job { id: self.new_id(), carried: true, ..job }
                }
            })
            .collect();
        self.start_attempt(id, by, jobs);
        Ok(())
    }

    fn add_artifact(&mut self, run_id: u64, name: &str, content: Vec<u8>, zipped: bool) -> u64 {
        let id = self.new_id();
        let artifact = Artifact {
            id,
            run_id,
            name: name.to_owned(),
            content: content.into(),
            zipped,
            breaks: false,
            sent: 0,
            created_at: self.now(),
        };
        let repo = self.run(run_id).repo.clone();
        self.repo_mut(&repo).artifacts.push(artifact);
        id
    }

    /// Asks a run to stop. Its jobs end with the next `advance`, or at once when forced. Gives false
    /// when the run was already over.
    pub fn cancel(&mut self, id: u64, force: bool) -> bool {
        let attempt = self.run_mut(id).latest_mut();
        if attempt.status == Status::Completed {
            return false;
        }
        attempt.cancelling = true;
        if force {
            self.stop_jobs(id);
        }
        true
    }

    fn stop_jobs(&mut self, id: u64) {
        for job in self.run(id).latest().jobs.clone() {
            if job.status != Status::Completed {
                self.end_job(id, job.id, Conclusion::Cancelled);
            }
        }
        self.settle(id);
    }

    fn advance(&mut self, id: u64, step_conclusion: Conclusion) -> bool {
        let now = self.now();
        let attempt = self.run_mut(id).latest_mut();
        let Some(job) = attempt.jobs.iter().find(|job| job.status != Status::Completed) else {
            return false;
        };
        let (job, status) = (job.id, job.status);
        attempt.updated_at = now;
        if attempt.cancelling {
            self.stop_jobs(id);
            return true;
        }
        match (job, status) {
            (job, Status::Queued) => self.start_job(id, job),
            (job, _) => self.end_step(id, job, step_conclusion),
        }
        self.settle(id);
        true
    }

    fn job_mut(&mut self, run: u64, job: u64) -> &mut Job {
        let jobs = &mut self.run_mut(run).latest_mut().jobs;
        jobs.iter_mut().find(|each| each.id == job).expect("the job is in the latest attempt")
    }

    fn start_job(&mut self, id: u64, job_id: u64) {
        let now = self.now();
        let attempt = self.run_mut(id).latest_mut();
        if attempt.status == Status::Queued {
            attempt.status = Status::InProgress;
            self.run_event(id, "in_progress");
        }
        let job = self.job_mut(id, job_id);
        job.started_at = now;
        if let Some(name) = job.environment.clone() {
            let (repo, branch) = (self.run(id).repo.clone(), self.run(id).branch.clone());
            // GitHub creates an environment the first time that a job names it.
            if self.repo(&repo).environment(&name).is_none() {
                self.add_environment(&repo, &name, None);
            }
            let environment = self.repo(&repo).environment(&name).expect("it exists by now");
            let (name, allowed) = (environment.name.clone(), &environment.branches);
            if allowed.as_ref().is_some_and(|branches| !branches.contains(&branch)) {
                // GitHub refuses the job before any step runs.
                self.job_mut(id, job_id).steps.clear();
                return self.end_job(id, job_id, Conclusion::Failure);
            }
            self.deploy(id, job_id, &repo, name);
        }
        let job = self.job_mut(id, job_id);
        job.status = Status::InProgress;
        job.steps[0].status = Status::InProgress;
        job.steps[0].started_at = Some(now);
        self.job_event(id, job_id, "in_progress");
    }

    fn end_step(&mut self, id: u64, job_id: u64, conclusion: Conclusion) {
        let now = self.now();
        let job = self.job_mut(id, job_id);
        let mut steps = job.steps.iter_mut().skip_while(|step| step.status != Status::InProgress);
        let step = steps.next().expect("a running job has a running step");
        step.status = Status::Completed;
        step.conclusion = Some(conclusion);
        step.completed_at = Some(now);
        match steps.next() {
            Some(next) if conclusion == Conclusion::Success => {
                next.status = Status::InProgress;
                next.started_at = Some(now);
            }
            _ => self.end_job(id, job_id, conclusion),
        }
    }

    fn end_job(&mut self, id: u64, job_id: u64, conclusion: Conclusion) {
        let now = self.now();
        let job = self.job_mut(id, job_id);
        for step in job.steps.iter_mut().filter(|step| step.status != Status::Completed) {
            let ran = step.status == Status::InProgress;
            step.status = Status::Completed;
            step.conclusion = Some(if ran { conclusion } else { Conclusion::Skipped });
            step.completed_at = Some(now);
        }
        job.status = Status::Completed;
        job.conclusion = Some(conclusion);
        job.completed_at = Some(now);
        if let Some(deployment) = job.deployment {
            let repo = self.run(id).repo.clone();
            let succeeded = conclusion == Conclusion::Success;
            let state = if succeeded { DeploymentState::Success } else { DeploymentState::Failure };
            self.set_deployment_state(&repo, deployment, state);
        }
        self.job_event(id, job_id, "completed");
    }

    /// Skips the remaining jobs after a failure, and ends the run once every job has ended.
    fn settle(&mut self, id: u64) {
        let attempt = self.run(id).latest();
        if attempt.status == Status::Completed {
            return;
        }
        let ended_with = |conclusion, count_carried: bool| {
            let mut jobs = attempt.jobs.iter().filter(|job| count_carried || !job.carried);
            jobs.any(|job| job.conclusion == Some(conclusion))
        };
        let bad = [Conclusion::Cancelled, Conclusion::Failure];
        // An old failure does not stop the jobs that were picked for this attempt.
        let stop = bad.iter().any(|each| ended_with(*each, false));
        let bad = bad.into_iter().find(|each| ended_with(*each, true));
        if stop {
            for job in attempt.jobs.clone().iter().filter(|job| job.status == Status::Queued) {
                self.job_mut(id, job.id).steps.clear();
                self.end_job(id, job.id, Conclusion::Skipped);
            }
        }
        let now = self.now();
        let attempt = self.run_mut(id).latest_mut();
        if attempt.jobs.iter().all(|job| job.status == Status::Completed) {
            attempt.status = Status::Completed;
            attempt.conclusion = Some(bad.unwrap_or(Conclusion::Success));
            attempt.updated_at = now;
            self.run_event(id, "completed");
        }
    }

    fn deploy(&mut self, run_id: u64, job_id: u64, repo: &str, environment: String) {
        let id = self.new_id();
        let run = self.run(run_id);
        let deployment = Deployment {
            id,
            environment,
            branch: run.branch.clone(),
            sha: run.sha.clone(),
            task: "deploy".into(),
            payload: json!({}),
            creator: run.latest().triggered_by.clone(),
            created_at: self.now(),
            statuses: Vec::new(),
            run_id,
            job_id,
        };
        let data = json!({ "deployment": self.deployment_json(self.repo(repo), &deployment) });
        self.repo_mut(repo).deployments.push(deployment);
        self.job_mut(run_id, job_id).deployment = Some(id);
        self.send_event(repo, "deployment", "created", data);
        self.set_deployment_state(repo, id, DeploymentState::InProgress);
    }

    fn set_deployment_state(&mut self, repo: &str, id: u64, state: DeploymentState) {
        let status = DeploymentStatus { id: self.new_id(), state, created_at: self.now() };
        let deployments = &mut self.repo_mut(repo).deployments;
        let deployment =
            deployments.iter_mut().find(|each| each.id == id).expect("the deployment exists");
        deployment.statuses.push(status.clone());
        let deployment = deployment.clone();
        // A successful deployment replaces the ones before it.
        let replaced: Vec<_> = deployments
            .iter()
            .filter(|each| {
                each.id != id && each.environment.eq_ignore_ascii_case(&deployment.environment)
            })
            .filter(|each| {
                each.statuses.last().is_some_and(|last| last.state == DeploymentState::Success)
            })
            .map(|each| each.id)
            .collect();
        let data = json!({
            "deployment": self.deployment_json(self.repo(repo), &deployment),
            "deployment_status": self.deployment_status_json(self.repo(repo), &deployment, &status),
        });
        // GitHub sends nothing when a deployment becomes inactive.
        if state != DeploymentState::Inactive {
            self.send_event(repo, "deployment_status", "created", data);
        }
        if state == DeploymentState::Success {
            for older in replaced {
                self.set_deployment_state(repo, older, DeploymentState::Inactive);
            }
        }
    }

    fn run_event(&mut self, id: u64, action: &str) {
        let run = self.run(id);
        let repo = run.repo.clone();
        let data = json!({
            "workflow_run": self.run_json(run, run.latest()),
            "workflow": self.workflow_json(self.repo(&repo), &run.workflow),
            "sender": self.user_json(&run.latest().triggered_by),
        });
        self.send_event(&repo, "workflow_run", action, data);
    }

    fn job_event(&mut self, id: u64, job_id: u64, action: &str) {
        let run = self.run(id);
        let repo = run.repo.clone();
        let job = run.latest().jobs.iter().find(|job| job.id == job_id).expect("the job exists");
        let data = json!({
            "workflow_job": self.job_json(run, run.latest(), job),
            "sender": self.user_json(&run.latest().triggered_by),
        });
        self.send_event(&repo, "workflow_job", action, data);
    }

    fn oidc_claims(&self, job_id: u64, audience: &str) -> Value {
        let (run, attempt, job) = self
            .runs
            .values()
            .flat_map(|run| run.attempts.iter().map(move |attempt| (run, attempt)))
            .flat_map(|(run, attempt)| attempt.jobs.iter().map(move |job| (run, attempt, job)))
            .find(|(_, _, job)| job.id == job_id)
            .expect("the job exists");
        assert_eq!(job.status, Status::InProgress, "only a running job can get a token");

        let now = self.now().timestamp();
        let repo = self.repo(&run.repo);
        let repository = format!("{}/{}", self.org.login, run.repo);
        let reference = format!("refs/heads/{}", run.branch);
        // New repos have IDs here since July 2026, so that a reused name does not match. Repos from
        // before that can still have the plain form.
        let subject = format!("{}@{}/{}@{}", self.org.login, self.org.id, run.repo, repo.id);
        let workflow_ref = format!("{repository}/{}@{reference}", run.workflow.path);
        let mut claims = json!({
            "iss": self.urls.oidc,
            "aud": audience,
            "sub": match &job.environment {
                Some(environment) => format!("repo:{subject}:environment:{environment}"),
                None => format!("repo:{subject}:ref:{reference}"),
            },
            "jti": Uuid::new_v4().to_string(),
            "iat": now,
            "nbf": now - 300,
            "exp": now + 300,
            "repository": repository,
            "repository_id": repo.id.to_string(),
            "repository_owner": self.org.login,
            "repository_owner_id": self.org.id.to_string(),
            "repository_visibility": if repo.private { "private" } else { "public" },
            "actor": run.started_by.login,
            "actor_id": run.started_by.id.to_string(),
            "ref": reference,
            "ref_type": "branch",
            "sha": run.sha,
            "workflow": run.workflow.name,
            "workflow_ref": workflow_ref,
            // These two differ from the workflow's own when a reusable workflow holds the job.
            "job_workflow_ref": workflow_ref,
            "job_workflow_sha": run.sha,
            "check_run_id": job.id.to_string(),
            "head_ref": "",
            "base_ref": "",
            "workflow_sha": run.sha,
            "event_name": run.event,
            "run_id": run.id.to_string(),
            "run_number": run.number.to_string(),
            "run_attempt": attempt.number.to_string(),
            "runner_environment": "github-hosted",
        });
        if let Some(environment) = &job.environment {
            claims["environment"] = json!(environment);
        }
        claims
    }
}
