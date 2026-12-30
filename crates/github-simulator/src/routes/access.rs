use super::{Answer, Failure};
use crate::{
    Simulator,
    state::{Level, Repo, Role, State, User},
};
use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION, request::Parts},
};

/// The signed-in person behind a request, and the app that they use.
pub struct Caller {
    pub login: String,
    pub app: u64,
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("token "))
}

impl State {
    pub fn caller(&self, headers: &HeaderMap) -> Option<Caller> {
        let token = bearer(headers)?;
        let grant = self.grants.iter().find(|grant| grant.access_token == token)?;
        (grant.expires_at > self.now())
            .then(|| Caller { login: grant.login.clone(), app: grant.app })
    }
}

impl FromRequestParts<Simulator> for Caller {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, simulator: &Simulator) -> Answer<Self> {
        simulator
            .with(|state| state.caller(&parts.headers))
            .ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "Bad credentials"))
    }
}

impl Caller {
    pub fn user<'a>(&self, state: &'a State) -> &'a User {
        state.user(&self.login)
    }

    /// Checks the app's own permission. A person's token never does more than the app may.
    pub fn check_app(&self, state: &State, permission: &str, level: Level) -> Answer<()> {
        let granted = state.apps[&self.app].permissions.get(permission);
        if granted.is_some_and(|granted| *granted >= level) {
            Ok(())
        } else {
            Err(Failure::new(StatusCode::FORBIDDEN, "Resource not accessible by integration"))
        }
    }

    /// Finds a repo that both the person and the app can see. GitHub hides the others.
    fn visible<'a>(&self, state: &'a State, owner: &str, name: &str) -> Answer<(&'a Repo, Role)> {
        let repo = state.repos.get(name).filter(|_| owner.eq_ignore_ascii_case(&state.org.login));
        let repo = repo.ok_or_else(Failure::not_found)?;
        let role = repo.role(&self.login).ok_or_else(Failure::not_found)?;
        if repo.private && !state.apps[&self.app].reaches(name) {
            return Err(Failure::not_found());
        }
        Ok((repo, role))
    }

    pub fn read<'a>(
        &self,
        state: &'a State,
        (owner, name): (&str, &str),
        permission: &str,
    ) -> Answer<&'a Repo> {
        let (repo, _) = self.visible(state, owner, name)?;
        // Everyone can read a public repo, whatever the app asked for.
        if repo.private {
            self.check_app(state, permission, Level::Read)?;
        }
        Ok(repo)
    }

    pub fn write<'a>(
        &self,
        state: &'a State,
        (owner, name): (&str, &str),
        permission: &str,
    ) -> Answer<&'a Repo> {
        let (repo, role) = self.visible(state, owner, name)?;
        if !state.apps[&self.app].reaches(name) {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                "Resource not accessible by integration",
            ));
        }
        self.check_app(state, permission, Level::Write)?;
        if role < Role::Write {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                "Must have write access to Repository.",
            ));
        }
        Ok(repo)
    }
}
