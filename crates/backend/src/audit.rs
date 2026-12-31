//! Every change goes through here. It is refused if the operator switched it off, and recorded.

use crate::{
    api::{repo_api::RepoApi, session::ActionName},
    database::audit::{self, Attempt},
    error::{ApiError, ApiResult, ErrorCode},
};
use serde::Serialize;
use serde_json::{Value, json};

/// Makes a change on GitHub. Without a record of the attempt, nothing is sent. `details` stay in the
/// database, so they must not hold anything that could be secret.
///
/// The work goes on when the browser goes away, so that the record gets its outcome.
pub async fn change<T: Serialize + Send + 'static>(
    repo: &RepoApi,
    action: ActionName,
    details: Value,
    work: impl Future<Output = ApiResult<T>> + Send + 'static,
) -> ApiResult<T> {
    let state = &repo.person.state;
    if state.settings.disabled_actions.contains(&action) {
        let message = "This action is switched off here";
        return Err(ApiError::new(ErrorCode::ActionDisabled, message));
    }
    let database = state.database.clone();
    let person = &repo.person.person;
    let attempt = Attempt {
        person_id: i64::try_from(person.id).map_err(ApiError::internal)?,
        person_login: person.login.clone(),
        action: action.text(),
        repo: repo.repo.full_name().to_lowercase(),
        details,
    };

    let task = tokio::spawn(async move {
        let id = audit::start(&database, &attempt).await?;
        let answer = work.await;
        let (outcome, result) = match &answer {
            Ok(result) => (json!("done"), Some(json!(result)).filter(|result| !result.is_null())),
            Err(error) => (json!(error.code), None),
        };
        // The change was made or refused by now, and the person has to hear which.
        let saved = audit::finish(&database, id, outcome.as_str(), result.as_ref()).await;
        if let Err(cause) = saved {
            tracing::error!(%cause, id, "the outcome of a change was not recorded");
        }
        answer
    });
    task.await.map_err(ApiError::internal)?
}
