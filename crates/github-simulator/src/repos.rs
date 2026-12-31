use crate::{
    Simulator,
    state::{Commit, Environment, Repo, Role, State, User, Workflow, random_hex},
    workflow_file::{WorkflowFile, is_workflow_path},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct RepoInput<'a> {
    pub private: bool,
    /// Login and role. The first person is the author of the first commit.
    pub access: &'a [(&'a str, Role)],
    /// Path and content.
    pub files: &'a [(&'a str, &'a str)],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Membership {
    None,
    Invited,
    Active,
}

impl Simulator {
    /// Adds a member of the organization.
    pub fn add_user(&self, login: &str) {
        self.with(|state| {
            let id = state.new_id();
            state.users.insert(login.to_owned(), User { id, login: login.to_owned() });
            state.members.insert(login.to_owned(), true);
        });
    }

    /// Changes whether a person is in the organization. An invited one is not a member until they
    /// accept. Someone who is not in it loses their teams, but keeps the access to repos that they
    /// have as an outside collaborator.
    pub fn set_membership(&self, login: &str, membership: Membership) {
        self.with(|state| {
            let login = state.user(login).login.clone();
            if membership == Membership::None {
                state.teams.values_mut().for_each(|team| {
                    team.remove(&login);
                });
                state.members.remove(&login);
            } else {
                state.members.insert(login, membership == Membership::Active);
            }
        });
    }

    /// Creates a team in the organization, or replaces its members.
    pub fn set_team(&self, slug: &str, logins: &[&str]) {
        self.with(|state| {
            let members =
                logins.iter().map(|login| (state.user(login).login.clone(), true)).collect();
            state.teams.retain(|known, _| !known.eq_ignore_ascii_case(slug));
            state.teams.insert(slug.to_owned(), members);
        });
    }

    /// Invites a person to a team. They are not a member until they accept, which never happens here.
    pub fn invite_to_team(&self, slug: &str, login: &str) {
        self.with(|state| {
            let login = state.user(login).login.clone();
            let mut teams = state.teams.iter_mut();
            let team = teams.find(|(known, _)| known.eq_ignore_ascii_case(slug));
            team.expect("a known team").1.insert(login, false);
        });
    }

    /// Adds a repo whose default branch is `main`.
    pub fn add_repo(&self, name: &str, input: RepoInput) {
        self.with(|state| {
            assert!(state.find_repo(&state.org.login, name).is_none(), "{name} exists already");
            let author = state.user(input.access.first().expect("someone with access").0).clone();
            let access = input
                .access
                .iter()
                .map(|(login, role)| (state.user(login).login.clone(), *role))
                .collect();
            let repo = Repo {
                id: state.new_id(),
                name: name.to_owned(),
                private: input.private,
                default_branch: "main".into(),
                created_at: state.now(),
                access,
                commits: Default::default(),
                branches: Default::default(),
                workflows: Default::default(),
                environments: Default::default(),
                branch_rules: Vec::new(),
                classic_protection: false,
                deployments: Vec::new(),
                artifacts: Vec::new(),
            };
            state.repos.insert(name.to_owned(), repo);
            state.commit(name, "main", author, "Initial commit", input.files);
        });
    }

    /// Changes what a person may do in a repo, or removes them from it.
    pub fn set_access(&self, repo: &str, login: &str, role: Option<Role>) {
        self.with(|state| {
            let login = state.user(login).login.clone();
            let access = &mut state.repo_mut(repo).access;
            match role {
                Some(role) => access.insert(login, role),
                None => access.remove(&login),
            };
        });
    }

    /// Lets the default branch change only through pull requests with this many reviews.
    pub fn protect(&self, repo: &str, reviews: u64) {
        let parameters = json!({
            "required_approving_review_count": reviews, "require_last_push_approval": true,
            "dismiss_stale_reviews_on_push": true,
        });
        let rule = json!({ "type": "pull_request", "parameters": parameters });
        self.set_branch_rules(repo, vec![rule], false);
    }

    /// Sets the rules that rulesets have for the default branch, as GitHub describes them, and whether it
    /// has the older kind of protection too.
    pub fn set_branch_rules(&self, repo: &str, rules: Vec<Value>, classic: bool) {
        self.with(|state| {
            let repo = state.repo_mut(repo);
            repo.branch_rules = rules;
            repo.classic_protection = classic;
        });
    }

    /// Adds an environment, or replaces it. It takes deployments from the given branches, or from any.
    pub fn add_environment(&self, repo: &str, name: &str, branches: Option<&[&str]>) {
        self.with(|state| {
            let branches =
                branches.map(|names| names.iter().map(|&name| name.to_owned()).collect());
            state.add_environment(repo, name, branches);
        });
    }

    /// Adds a commit, and starts the workflows that listen for pushes. A new branch starts from the
    /// default one. Gives the SHA.
    pub fn push(
        &self,
        repo: &str,
        branch: &str,
        by: &str,
        message: &str,
        files: &[(&str, &str)],
    ) -> String {
        self.with(|state| {
            let author = state.user(by).clone();
            let commit = state.commit(repo, branch, author.clone(), message, files);
            for (path, text) in commit.files.iter().filter(|(path, _)| is_workflow_path(path)) {
                let file = WorkflowFile::parse(path, text);
                let enabled =
                    state.repo(repo).workflows.get(path).is_none_or(|known| known.enabled);
                if enabled && file.starts_on_push(branch) {
                    state.create_run(repo, path, &file, branch, &commit, &author, "push");
                }
            }
            commit.sha
        })
    }

    pub fn head(&self, repo: &str, branch: &str) -> String {
        self.with(|state| state.repo(repo).branches[branch].clone())
    }

    /// The ID of the workflow in a file on the default branch.
    pub fn workflow_id(&self, repo: &str, path: &str) -> u64 {
        self.with(|state| state.repo(repo).workflows[path].id)
    }
}

impl State {
    pub fn add_environment(&mut self, repo: &str, name: &str, branches: Option<Vec<String>>) {
        let environment = Environment {
            id: self.new_id(),
            name: name.to_owned(),
            branches,
            created_at: self.now(),
        };
        let environments = &mut self.repo_mut(repo).environments;
        environments.retain(|known, _| !known.eq_ignore_ascii_case(name));
        environments.insert(name.to_owned(), environment);
    }

    fn commit(
        &mut self,
        repo: &str,
        branch: &str,
        author: User,
        message: &str,
        files: &[(&str, &str)],
    ) -> Commit {
        let date = self.now();
        let repo_name = repo;
        let repo = self.repo_mut(repo);
        let parent = repo.commit(branch).or_else(|| repo.commit(&repo.default_branch));
        let mut all_files: BTreeMap<_, _> =
            parent.map(|commit| commit.files.clone()).unwrap_or_default();
        all_files.extend(files.iter().map(|(path, text)| (path.to_string(), text.to_string())));
        let commit = Commit {
            sha: random_hex(40),
            parent: parent.map(|commit| commit.sha.clone()),
            message: message.to_owned(),
            author,
            date,
            files: all_files,
        };
        repo.branches.insert(branch.to_owned(), commit.sha.clone());
        repo.commits.insert(commit.sha.clone(), commit.clone());
        if branch == repo.default_branch {
            for (path, text) in commit.files.iter().filter(|(path, _)| is_workflow_path(path)) {
                self.register_workflow(repo_name, path, &WorkflowFile::parse(path, text));
            }
        }
        commit
    }

    /// GitHub keeps a workflow's ID for as long as its path stays the same.
    pub fn register_workflow(&mut self, repo: &str, path: &str, file: &WorkflowFile) -> Workflow {
        let name = file.name.clone().unwrap_or_else(|| path.to_owned());
        let new = Workflow {
            id: self.new_id(),
            path: path.to_owned(),
            name: name.clone(),
            enabled: true,
            created_at: self.now(),
        };
        let workflow = self.repo_mut(repo).workflows.entry(path.to_owned()).or_insert(new);
        workflow.name = name;
        workflow.clone()
    }
}
