use super::common::Person;
use crate::error::{ApiError, ApiResult};
use axum::{Json, http::StatusCode};
use serde::Serialize;
use utoipa::ToSchema;

/// A change that operators can switch off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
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
pub async fn get_session() -> Json<Session> {
    Json(Session::SignedOut)
}

/// Sign out.
#[utoipa::path(delete, path = "/session", responses((status = 204)))]
pub async fn sign_out() -> ApiResult<StatusCode> {
    Err(ApiError::not_implemented())
}
