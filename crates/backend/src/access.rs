//! Who may use this deployment: active members of the organization, and only those of one team if the
//! operator chose one.

use crate::{
    AppState,
    github::{Auth, GitHubError},
    github_app::{GitHubApp, Owner},
};
use reqwest::StatusCode;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Allowed,
    NotInOrganization,
    NotInTeam,
}

/// Asks GitHub, as the person whose token this is. An error means that GitHub gave no clear answer.
pub async fn check(
    state: &AppState,
    app: &GitHubApp,
    access_token: &str,
) -> Result<Access, GitHubError> {
    #[derive(Deserialize)]
    struct Person {
        login: String,
    }
    #[derive(Deserialize)]
    struct Membership {
        /// Also `pending`, before the person accepts an invitation.
        state: String,
        organization: Owner,
        user: Person,
    }
    #[derive(Deserialize)]
    struct TeamMembership {
        state: String,
    }

    let auth = Auth::Bearer(access_token);
    let organization = &*state.settings.organization;
    let path = format!("/user/memberships/orgs/{organization}");
    let Some(member) = found(state.github.get::<Membership>(auth, &path).await)? else {
        return Ok(Access::NotInOrganization);
    };
    if member.state != "active" || member.organization.id != app.organization_id {
        return Ok(Access::NotInOrganization);
    }

    let Some(team) = &state.settings.team else { return Ok(Access::Allowed) };
    let login = &member.user.login;
    let path = format!("/orgs/{organization}/teams/{}/memberships/{login}", &**team);
    let member = found(state.github.get::<TeamMembership>(auth, &path).await)?;
    Ok(match member {
        Some(member) if member.state == "active" => Access::Allowed,
        _ => Access::NotInTeam,
    })
}

/// GitHub answers "not found" to people who are not members, and "forbidden" if the organization
/// blocks the app or wants single sign-on first.
fn found<T>(answer: Result<T, GitHubError>) -> Result<Option<T>, GitHubError> {
    match answer {
        Ok(found) => Ok(Some(found)),
        Err(GitHubError::Refused {
            status: StatusCode::NOT_FOUND | StatusCode::FORBIDDEN, ..
        }) => Ok(None),
        Err(error) => Err(error),
    }
}
