use crate::{
    Simulator,
    keys::KeyPair,
    state::{App, Grant, Installation, Level, State, Webhook, random_hex},
};
use chrono::TimeDelta;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

/// The parts of a GitHub App manifest that the simulator uses.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AppInput {
    pub name: String,
    pub url: String,
    pub redirect_url: Option<String>,
    pub callback_urls: Vec<String>,
    pub setup_url: Option<String>,
    pub hook_attributes: Option<HookInput>,
    pub default_permissions: BTreeMap<String, Level>,
    pub default_events: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HookInput {
    pub url: String,
    pub active: Option<bool>,
}

/// What a person's sign-in gives the app.
#[derive(Clone, Debug)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

impl AppInput {
    /// An app that asks for the permissions and events in the design.
    pub fn for_tests(callback_url: &str, webhook_url: &str) -> Self {
        let permissions = [
            ("actions", Level::Write),
            ("contents", Level::Read),
            ("deployments", Level::Read),
            ("members", Level::Read),
        ];
        let events =
            ["workflow_run", "workflow_job", "deployment", "deployment_status", "repository"];
        Self {
            name: "Custom UI".into(),
            url: "https://custom-ui.example".into(),
            callback_urls: vec![callback_url.to_owned()],
            hook_attributes: Some(HookInput { url: webhook_url.to_owned(), active: None }),
            default_permissions: permissions.map(|(name, level)| (name.to_owned(), level)).into(),
            default_events: events.map(str::to_owned).into(),
            ..Self::default()
        }
    }
}

impl Simulator {
    /// Registers an app without the browser steps.
    pub fn add_app(&self, input: AppInput) -> App {
        self.with(|state| {
            let id = state.add_app(input);
            state.apps[&id].clone()
        })
    }

    /// Installs an app on some repos, or on all of them.
    pub fn install(&self, app: u64, by: &str, repos: Option<&[&str]>) {
        let repos = repos.map(|names| names.iter().map(|&name| name.to_owned()).collect());
        self.with(|state| state.install(app, by, repos));
    }

    pub fn uninstall(&self, app: u64, by: &str) {
        self.with(|state| {
            let data = json!({
                "installation": state.installation_json(&state.apps[&app]),
                "sender": state.user_json(state.user(by)),
            });
            state.apps.get_mut(&app).expect("the app exists").installation = None;
            state.send_to_app(app, "installation", "deleted", data);
        });
    }

    /// Signs a person in without the browser steps.
    pub fn sign_in(&self, app: u64, login: &str) -> Tokens {
        self.with(|state| {
            let login = state.user(login).login.clone();
            let grant = state.grant(app, login);
            Tokens { access_token: grant.access_token, refresh_token: grant.refresh_token }
        })
    }

    /// How many sign-ins still work, to any app.
    pub fn sign_in_count(&self) -> usize {
        self.with(|state| state.grants.len())
    }

    /// Gives the apps and sign-ins as text, so that another simulator can go on with them.
    pub fn save_apps(&self) -> String {
        self.with(|state| {
            let saved = json!({
                "apps": state.apps, "grants": state.grants, "last_id": state.last_id(),
            });
            serde_json::to_string(&saved).expect("plain data")
        })
    }

    /// Goes on with what [`Self::save_apps`] gave.
    pub fn restore_apps(&self, saved: &str) -> serde_json::Result<()> {
        #[derive(Deserialize)]
        struct Saved {
            apps: BTreeMap<u64, App>,
            grants: Vec<Grant>,
            /// Others remember the IDs of runs too, so none may be given out twice.
            #[serde(default)]
            last_id: u64,
        }
        let saved: Saved = serde_json::from_str(saved)?;
        self.with(|state| {
            let installations = saved.apps.values().filter_map(|app| app.installation.as_ref());
            let ids = installations.map(|each| each.id).chain(saved.apps.keys().copied());
            state.skip_ids(ids.max().unwrap_or(0).max(saved.last_id));
            state.apps = saved.apps;
            state.grants = saved.grants;
        });
        Ok(())
    }

    /// Acts out a person removing the app from their GitHub account. Their tokens stop working.
    pub fn revoke_authorization(&self, app: u64, login: &str) {
        self.with(|state| {
            state.grants.retain(|grant| grant.app != app || grant.login != login);
            let data = json!({ "sender": state.user_json(state.user(login)) });
            state.send_to_app(app, "github_app_authorization", "revoked", data);
        });
    }
}

/// The permission that an app needs before it can get an event.
pub fn permission_for(event: &str) -> Option<&'static str> {
    match event {
        "workflow_run" | "workflow_job" => Some("actions"),
        "deployment" | "deployment_status" => Some("deployments"),
        _ => None,
    }
}

impl App {
    pub(crate) fn receives(&self, event: &str) -> bool {
        self.events.iter().any(|each| each == event)
            && permission_for(event).is_none_or(|needed| self.permissions.contains_key(needed))
    }
}

impl State {
    pub fn add_app(&mut self, input: AppInput) -> u64 {
        let id = self.new_id();
        let mut permissions = input.default_permissions;
        permissions.insert("metadata".into(), Level::Read);
        let app = App {
            id,
            slug: input.name.to_lowercase().replace(' ', "-"),
            name: input.name,
            url: input.url,
            client_id: format!("Iv23{}", random_hex(16)),
            client_secret: random_hex(40),
            key: KeyPair::generate(),
            callback_urls: input.callback_urls,
            setup_url: input.setup_url,
            webhook: match input.hook_attributes {
                Some(hook) => Webhook {
                    url: hook.url,
                    secret: random_hex(40),
                    active: hook.active.unwrap_or(true),
                },
                None => Webhook { url: String::new(), secret: String::new(), active: false },
            },
            permissions,
            events: input.default_events,
            created_at: self.now(),
            installation: None,
        };
        self.apps.insert(id, app);
        id
    }

    pub fn install(&mut self, app: u64, by: &str, repos: Option<Vec<String>>) {
        let installation = Installation { id: self.new_id(), repos };
        self.apps.get_mut(&app).expect("the app exists").installation = Some(installation);
        let installed = &self.apps[&app];
        let repos = self.repos.values().filter(|repo| installed.reaches(&repo.name));
        let data = json!({
            "installation": self.installation_json(installed),
            "repositories": repos.map(|repo| self.repo_json(repo, None)).collect::<Vec<_>>(),
            "sender": self.user_json(self.user(by)),
        });
        self.send_to_app(app, "installation", "created", data);
    }

    pub fn grant(&mut self, app: u64, login: String) -> Grant {
        let now = self.now();
        let grant = Grant {
            app,
            login,
            access_token: format!("ghu_{}", random_hex(36)),
            expires_at: now + TimeDelta::hours(8),
            refresh_token: format!("ghr_{}", random_hex(76)),
            refresh_expires_at: now + TimeDelta::seconds(15_897_600),
        };
        self.grants.push(grant.clone());
        grant
    }
}
