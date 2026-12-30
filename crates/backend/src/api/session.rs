use super::common::Person;
use crate::{AppState, auth::cookies, error::ApiResult, sessions, sessions::SignedIn};
use axum::{Json, extract::State, http::StatusCode};
use axum_extra::extract::CookieJar;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

/// A change that operators can switch off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum ActionName {
    #[serde(rename = "workflow.dispatch")]
    WorkflowDispatch,
    #[serde(rename = "workflow.enable")]
    WorkflowEnable,
    #[serde(rename = "workflow.disable")]
    WorkflowDisable,
    #[serde(rename = "run.rerun")]
    RunRerun,
    #[serde(rename = "run.cancel")]
    RunCancel,
    #[serde(rename = "approval.request")]
    ApprovalRequest,
    #[serde(rename = "approval.approve")]
    ApprovalApprove,
    #[serde(rename = "approval.reject")]
    ApprovalReject,
    #[serde(rename = "approval.cancel")]
    ApprovalCancel,
}

impl ActionName {
    pub fn from_text(name: &str) -> Option<Self> {
        serde_json::from_value(Value::from(name)).ok()
    }

    pub fn text(self) -> String {
        json!(self).as_str().expect("a name is text").to_owned()
    }
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Session {
    SignedOut,
    #[serde(rename_all = "camelCase")]
    SignedIn {
        person: Person,
        /// The one GitHub organization that this deployment serves.
        organization: String,
        /// Actions that the operator switched off.
        disabled_actions: Vec<ActionName>,
    },
}

/// Who is signed in.
#[utoipa::path(get, path = "/session", responses((status = 200, body = Session)))]
pub async fn get_session(
    State(state): State<AppState>,
    jar: CookieJar,
) -> ApiResult<Json<Session>> {
    let Some(signed_in) = SignedIn::find(&state, &jar).await? else {
        return Ok(Json(Session::SignedOut));
    };
    Ok(Json(Session::SignedIn {
        person: signed_in.person,
        organization: state.settings.organization.to_string(),
        disabled_actions: state.settings.disabled_actions.clone(),
    }))
}

/// Sign out.
#[utoipa::path(delete, path = "/session", responses((status = 204)))]
pub async fn sign_out(
    State(state): State<AppState>,
    jar: CookieJar,
) -> ApiResult<(CookieJar, StatusCode)> {
    sessions::end(&state, &jar).await?;
    Ok((cookies::remove_session(&state, jar), StatusCode::NO_CONTENT))
}
