//! The API that the frontend and plugins use. These types and handlers are its only definition:
//! `openapi.json` and the TypeScript types are generated from them.
//!
//! Handlers that answer `not_implemented` fix the contract for a later piece of the build.

pub mod approvals;
pub mod common;
pub mod deployments;
pub mod github;
pub mod repos;
pub mod runs;
pub mod session;
pub mod signals;
pub mod workflows;

use crate::{
    AppState,
    error::{ApiError, ErrorCode, ErrorResponse},
};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, header::CACHE_CONTROL},
};
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa::{
    OpenApi,
    openapi::{self, Content, Ref, RefOr, ResponseBuilder, schema::Schema},
};
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(OpenApi)]
#[openapi(
    info(title = "GitHub Custom UI API", version = "1.0.0", license(name = "None")),
    servers((url = "/api/v1")),
    components(schemas(ErrorResponse, session::ActionName))
)]
struct Description;

fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::with_openapi(Description::openapi())
        .routes(routes!(session::get_session, session::sign_out))
        .routes(routes!(repos::list_repos))
        .routes(routes!(repos::get_repo))
        .routes(routes!(workflows::list_workflows))
        .routes(routes!(workflows::get_workflow_form))
        .routes(routes!(workflows::dispatch_workflow))
        .routes(routes!(workflows::enable_workflow))
        .routes(routes!(workflows::disable_workflow))
        .routes(routes!(runs::list_runs))
        .routes(routes!(runs::get_run))
        .routes(routes!(runs::list_jobs))
        .routes(routes!(runs::list_artifacts))
        .routes(routes!(runs::get_job_log))
        .routes(routes!(runs::rerun_run))
        .routes(routes!(runs::cancel_run))
        .routes(routes!(deployments::list_environments))
        .routes(routes!(deployments::list_deployments))
        .routes(routes!(approvals::list_approvals))
        .routes(routes!(approvals::get_approval))
        .routes(routes!(approvals::request_approval))
        .routes(routes!(approvals::approve))
        .routes(routes!(approvals::reject))
        .routes(routes!(approvals::cancel_approval))
        .routes(routes!(signals::stream_signals))
        .routes(routes!(github::read_github))
}

pub fn router() -> Router<AppState> {
    let (router, _) = routes().split_for_parts();
    router
        .fallback(|| async { ApiError::new(ErrorCode::NotFound, "There is no such API route") })
        .method_not_allowed_fallback(|| async {
            ApiError::new(ErrorCode::NotFound, "There is no such API route")
        })
        .layer(DefaultBodyLimit::max(256 * 1024))
        // Answers hold what one person can see, so nothing on the way may keep a copy.
        .layer(SetResponseHeaderLayer::overriding(
            CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
}

/// The API description, as the text of `openapi.json`.
pub fn openapi_json() -> String {
    let mut description = routes().into_openapi();
    finish(&mut description);
    description.to_pretty_json().expect("the description is plain data") + "\n"
}

/// Adds what is true for the whole API, so that it is not repeated on every type and handler.
fn finish(description: &mut openapi::OpenApi) {
    let error = ResponseBuilder::new()
        .description("The request failed")
        .content("application/json", Content::new(Some(Ref::from_schema_name("ErrorResponse"))))
        .build();
    for path in description.paths.paths.values_mut() {
        for operation in [&mut path.get, &mut path.post, &mut path.delete].into_iter().flatten() {
            operation.tags = None;
            for response in operation.responses.responses.values_mut() {
                // OpenAPI wants a text here, and the schema already says what is sent.
                if let RefOr::T(response) = response {
                    response.description = "OK".into();
                }
            }
            operation.responses.responses.insert("default".into(), RefOr::T(error.clone()));
        }
    }
    let schemas = description.components.iter_mut().flat_map(|components| &mut components.schemas);
    for (name, schema) in schemas {
        // The backend always sends every field, with null for an empty one. Requests can leave them out.
        if !name.ends_with("Body") {
            require_all(schema);
        }
    }
}

fn require_all(schema: &mut RefOr<Schema>) {
    let RefOr::T(schema) = schema else { return };
    match schema {
        Schema::Object(object) => {
            object.required = object.properties.keys().cloned().collect();
            object.properties.values_mut().for_each(require_all);
        }
        Schema::OneOf(one_of) => one_of.items.iter_mut().for_each(require_all),
        Schema::AllOf(all_of) => all_of.items.iter_mut().for_each(require_all),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn openapi_file_is_current() {
        let saved = include_str!("../../../../openapi.json");
        assert!(saved == openapi_json(), "openapi.json is out of date, so run `npm run generate`");
    }

    /// The description is made by utoipa and the answers by serde, which can disagree about names.
    #[test]
    fn the_description_names_fields_like_the_answers_do() {
        fn check(value: &Value) {
            if let Some(properties) = value.get("properties").and_then(Value::as_object) {
                for name in properties.keys() {
                    assert!(!name.contains('_'), "{name} is not in camel case");
                }
            }
            match value {
                Value::Object(fields) => fields.values().for_each(check),
                Value::Array(items) => items.iter().for_each(check),
                _ => {}
            }
        }
        check(&serde_json::from_str(&openapi_json()).unwrap());

        let repo: common::RepoRef =
            serde_json::from_value(json!({ "owner": "acme", "name": "web" })).unwrap();
        assert_eq!(
            serde_json::to_value(signals::ChangeSignal::Job { repo, run_id: 1, job_id: 2 })
                .unwrap(),
            json!({ "type": "job", "repo": { "owner": "acme", "name": "web" }, "runId": 1, "jobId": 2 })
        );
        assert_eq!(
            serde_json::from_value::<runs::RerunBody>(json!({ "jobs": "one", "jobId": 2 }))
                .unwrap(),
            runs::RerunBody::One { job_id: 2 }
        );
    }

    #[test]
    fn names_from_outside_cannot_change_a_github_address() {
        let name = |text: &str| common::Name::try_from(text.to_owned());
        for bad in ["", ".", "..", "a/b", "a?b", "a%2Fb", "a b", "é"] {
            assert!(name(bad).is_err(), "{bad}");
        }
        for good in ["acme", "my.repo_1-x", ".github"] {
            assert!(name(good).is_ok(), "{good}");
        }
        let sha = |text: &str| common::Sha::try_from(text.to_owned());
        assert!(sha(&"a1".repeat(20)).is_ok());
        assert!(sha("main").is_err() && sha(&"A1".repeat(20)).is_err());
    }

    #[test]
    fn links_are_web_addresses() {
        assert!(common::Link::new("https://example.com/x").is_some());
        assert!(common::Link::new("javascript:alert(1)").is_none());
        assert!(common::Link::new("/relative").is_none());
    }
}
