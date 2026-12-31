use crate::{
    api::{common::Name, session::ActionName},
    database::Address,
    frontend::Frontend,
    github::GitHubUrls,
};
use anyhow::{Context, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::Path;
use url::Url;

/// Has no `Debug`, because that would print secrets.
pub struct Config {
    pub port: u16,
    pub database: Address,
    pub settings: Settings,
}

/// What the operator decides about this deployment.
pub struct Settings {
    /// Where browsers reach the app. It has no path.
    pub public_url: Url,
    /// Where GitHub sends webhooks, or none if GitHub cannot reach this deployment.
    pub webhook_url: Option<Url>,
    /// The one GitHub organization that this deployment serves.
    pub organization: Name,
    /// The slug of a team in the organization. Only its members get in, or every member of the
    /// organization if there is none.
    pub team: Option<Name>,
    pub encryption_key: [u8; 32],
    pub github: GitHubUrls,
    /// Keeps the live data of jobs, or none if the backend does that itself.
    pub redis: Option<redis::Client>,
    /// The built frontend, or none if something else serves it, like in development.
    pub frontend: Option<Frontend>,
    /// Nobody can do these here, whatever GitHub allows them.
    pub disabled_actions: Vec<ActionName>,
}

impl Config {
    /// Errors name the setting and never repeat its value, which can be secret. An empty setting
    /// counts as not set.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let get = |name: &str| get(name).filter(|value| !value.is_empty());
        Ok(Self {
            port: match get("PORT") {
                Some(port) => port.parse().ok().context("PORT is not a port number")?,
                None => 4000,
            },
            database: Address::parse(&get("DATABASE_URL").context("DATABASE_URL is not set")?)
                .context("DATABASE_URL is not the address of a PostgreSQL or SQLite database")?,
            settings: Settings::from_env(get)?,
        })
    }
}

impl Settings {
    fn from_env(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let web_address = |name: &str| {
            let parse = |text: String| {
                Url::parse(&text)
                    .ok()
                    .filter(|url| matches!(url.scheme(), "http" | "https"))
                    .with_context(|| format!("{name} is not a web address"))
            };
            get(name).map(parse).transpose()
        };

        let public_url = web_address("PUBLIC_URL")?.context("PUBLIC_URL is not set")?;
        ensure!(
            public_url.as_str() == format!("{}/", public_url.origin().ascii_serialization()),
            "PUBLIC_URL has more than a host and a port"
        );
        let local = matches!(public_url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            public_url.scheme() == "https" || local,
            "PUBLIC_URL has to start with https, except on localhost"
        );
        let webhook_url = match web_address("WEBHOOK_URL")? {
            None if public_url.scheme() == "https" => Some(public_url.join("/webhooks/github")?),
            given => given,
        };

        let key = get("ENCRYPTION_KEY").context("ENCRYPTION_KEY is not set")?;
        let key = STANDARD.decode(key.trim()).ok().and_then(|key| key.try_into().ok());

        Ok(Self {
            public_url,
            webhook_url,
            organization: get("GITHUB_ORG")
                .context("GITHUB_ORG is not set")?
                .try_into()
                .map_err(|_| anyhow!("GITHUB_ORG is not the name of an organization"))?,
            team: get("GITHUB_TEAM")
                .map(Name::try_from)
                .transpose()
                .map_err(|_| anyhow!("GITHUB_TEAM is not the short name of a team"))?,
            encryption_key: key.context(
                "ENCRYPTION_KEY is not 32 bytes in base64, as `openssl rand -base64 32` gives",
            )?,
            github: match web_address("SIMULATED_GITHUB_URL")? {
                Some(url) => {
                    let internal = web_address("SIMULATED_GITHUB_INTERNAL_URL")?;
                    GitHubUrls::simulated(&url, internal.as_ref().unwrap_or(&url))
                }
                None => GitHubUrls::default(),
            },
            // The cause is left out, because it can repeat the password.
            redis: get("REDIS_URL")
                .map(|url| redis::Client::open(url.trim()).ok())
                .map(|client| client.context("REDIS_URL is not the address of a Redis server"))
                .transpose()?,
            frontend: get("FRONTEND_DIR")
                .map(|folder| Frontend::open(Path::new(&folder)))
                .transpose()?,
            disabled_actions: get("DISABLED_ACTIONS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ActionName::from_text)
                .collect::<Option<_>>()
                .context("DISABLED_ACTIONS has a name that is not an action")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    /// Good settings with some changed.
    fn config(changes: &[(&str, &str)]) -> anyhow::Result<Config> {
        let good = [
            ("DATABASE_URL", "postgres://user:pw@db/app"),
            ("PUBLIC_URL", "https://ci.example.com"),
            ("GITHUB_ORG", "acme"),
            ("ENCRYPTION_KEY", KEY),
        ];
        Config::from_env(|name| {
            let mut settings = changes.iter().chain(&good);
            settings.find(|(each, _)| *each == name).map(|(_, value)| value.to_string())
        })
    }

    #[test]
    fn a_bad_setting_is_named_without_its_value() {
        for (name, value, message) in [
            ("PORT", "hunter2", "PORT is not a port number"),
            ("DATABASE_URL", "", "DATABASE_URL is not set"),
            (
                "DATABASE_URL",
                "postgres://user:hunter2@db:port/app",
                "DATABASE_URL is not the address of a PostgreSQL or SQLite database",
            ),
            (
                "DATABASE_URL",
                "sqlite::memory:hunter2",
                "DATABASE_URL is not the address of a PostgreSQL or SQLite database",
            ),
            ("PUBLIC_URL", "", "PUBLIC_URL is not set"),
            ("PUBLIC_URL", "hunter2", "PUBLIC_URL is not a web address"),
            (
                "PUBLIC_URL",
                "https://x.example/hunter2",
                "PUBLIC_URL has more than a host and a port",
            ),
            (
                "PUBLIC_URL",
                "http://hunter2.example",
                "PUBLIC_URL has to start with https, except on localhost",
            ),
            ("GITHUB_TEAM", "hunter/2", "GITHUB_TEAM is not the short name of a team"),
            ("GITHUB_ORG", "hunter/2", "GITHUB_ORG is not the name of an organization"),
            (
                "REDIS_URL",
                "http://user:hunter2@cache",
                "REDIS_URL is not the address of a Redis server",
            ),
            ("FRONTEND_DIR", "/hunter2", "FRONTEND_DIR has no index.html"),
            (
                "DISABLED_ACTIONS",
                "run.cancel,hunter2",
                "DISABLED_ACTIONS has a name that is not an action",
            ),
            (
                "ENCRYPTION_KEY",
                "aHVudGVyMg==",
                "ENCRYPTION_KEY is not 32 bytes in base64, as `openssl rand -base64 32` gives",
            ),
        ] {
            let error = config(&[(name, value)]).err().unwrap();
            assert_eq!(format!("{error:?}").lines().next(), Some(message));
            assert!(!format!("{error:?}").contains("hunter"));
        }
    }

    #[test]
    fn operators_can_switch_off_actions() {
        let disabled =
            |changes: &[(&str, &str)]| config(changes).unwrap().settings.disabled_actions;
        assert_eq!(disabled(&[]), []);
        assert_eq!(
            disabled(&[("DISABLED_ACTIONS", " run.cancel, workflow.dispatch,")]),
            [ActionName::RunCancel, ActionName::WorkflowDispatch]
        );
    }

    #[test]
    fn webhooks_go_to_the_public_address_unless_the_operator_says_otherwise() {
        let webhook_url = |changes: &[(&str, &str)]| {
            config(changes).unwrap().settings.webhook_url.map(String::from)
        };
        assert_eq!(config(&[]).unwrap().port, 4000);
        assert_eq!(webhook_url(&[]).unwrap(), "https://ci.example.com/webhooks/github");
        let local = ("PUBLIC_URL", "http://localhost:5173");
        assert_eq!(webhook_url(&[local]), None);
        let tunnel = ("WEBHOOK_URL", "https://tunnel.example/hook");
        assert_eq!(webhook_url(&[local, tunnel]).unwrap(), "https://tunnel.example/hook");
    }
}
