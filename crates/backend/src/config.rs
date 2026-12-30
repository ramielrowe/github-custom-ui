use anyhow::{Context, anyhow};
use sqlx::postgres::PgConnectOptions;

/// Has no `Debug`, because that would print the database password.
pub struct Config {
    pub port: u16,
    pub database: PgConnectOptions,
}

impl Config {
    /// Errors name the setting and never repeat its value, which can be secret.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        Ok(Self {
            port: match get("PORT") {
                Some(port) => port.parse().ok().context("PORT is not a port number")?,
                None => 4000,
            },
            database: get("DATABASE_URL")
                .context("DATABASE_URL is not set")?
                .parse()
                .map_err(|_| anyhow!("DATABASE_URL is not a PostgreSQL address"))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_setting_is_named_without_its_value() {
        let config = Config::from_env(|name| {
            (name == "DATABASE_URL").then(|| "postgres://user:pw@db/app".into())
        });
        assert_eq!(config.unwrap().port, 4000);

        let error = Config::from_env(|name| {
            (name == "DATABASE_URL").then(|| "postgres://user:hunter2@db:port/app".into())
        });
        assert_eq!(
            format!("{:?}", error.err().unwrap()).lines().next(),
            Some("DATABASE_URL is not a PostgreSQL address")
        );
        assert!(Config::from_env(|_| None).is_err());
    }
}
