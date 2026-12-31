//! The API that the frontend and plugins use. These types and handlers are its only definition:
//! `openapi.json` and the TypeScript types are generated from them.

pub mod approvals;
pub mod artifacts;
pub mod common;
pub mod deployments;
pub mod github;
pub mod live_data;
pub mod repo_api;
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
    extract::{DefaultBodyLimit, Request},
    http::{HeaderValue, Method, header::CACHE_CONTROL},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use tower_http::set_header::SetResponseHeaderLayer;
use utoipa::{
    OpenApi,
    openapi::{
        self, Content, Ref, RefOr, ResponseBuilder,
        schema::{AdditionalProperties, ArrayItems, Schema},
    },
};
use utoipa_axum::{router::OpenApiRouter, routes};

const CHANGE_HEADER: &str = "x-custom-ui";
/// The ID of the person that a page shows. All windows of a browser share one session, so the page can
/// be older than the session.
pub const PERSON_HEADER: &str = "x-custom-ui-person";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "GitHub Custom UI API",
        version = "1.0.0",
        license(name = "Apache 2.0", identifier = "Apache-2.0"),
        description = "Requests that are not GET need the header `x-custom-ui`, with any value. \
                       Apart from signing out, they also need `x-custom-ui-person`, with the ID of \
                       the person that the page shows. If someone else is signed in, the request \
                       fails with `person_changed`. GET requests can send it too. \
                       An empty query parameter counts as not given."
    ),
    servers((url = "/api/v1")),
    components(schemas(ErrorResponse, common::FullName, session::ActionName))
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
        .routes(routes!(artifacts::list_artifacts))
        .routes(routes!(artifacts::list_artifact_files))
        .routes(routes!(artifacts::read_artifact_file))
        .routes(routes!(live_data::read_live_data))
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

pub async fn no_route() -> ApiError {
    ApiError::new(ErrorCode::NotFound, "There is no such address")
}

/// Changes need a header that other sites cannot make a browser send, whatever its value. Without
/// this, a form on another site could act with the person's cookie.
async fn refuse_other_sites(request: Request, next: Next) -> Response {
    if request.method() != Method::GET && !request.headers().contains_key(CHANGE_HEADER) {
        let message = format!("Requests that change something need the header {CHANGE_HEADER}");
        return ApiError::new(ErrorCode::InvalidRequest, message).into_response();
    }
    next.run(request).await
}

pub fn router() -> Router<AppState> {
    let (router, _) = routes().split_for_parts();
    router
        .fallback(no_route)
        .method_not_allowed_fallback(no_route)
        .layer(from_fn(refuse_other_sites))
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
        if name.ends_with("Body") {
            refuse_other_fields(schema);
        } else {
            require_all(schema);
        }
        if let Some(item) = name.strip_prefix("Page_") {
            refer_to_item(schema, item);
        }
    }
}

/// utoipa writes the whole item type into each kind of page. This points to the type instead.
fn refer_to_item(page: &mut RefOr<Schema>, item: &str) {
    let RefOr::T(Schema::Object(page)) = page else { panic!("a page is an object") };
    let Some(RefOr::T(Schema::Array(items))) = page.properties.get_mut("items") else {
        panic!("a page has a list of items")
    };
    items.items = ArrayItems::RefOrSchema(Box::new(Ref::from_schema_name(item).into()));
}

/// utoipa leaves this out for the variants of an enum.
fn refuse_other_fields(body: &mut RefOr<Schema>) {
    let RefOr::T(Schema::OneOf(variants)) = body else { return };
    for variant in &mut variants.items {
        if let RefOr::T(Schema::Object(variant)) = variant {
            variant.additional_properties = Some(Box::new(AdditionalProperties::FreeForm(false)));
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
        Schema::Array(array) => {
            if let ArrayItems::RefOrSchema(items) = &mut array.items {
                require_all(items);
            }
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
        let vague = json!({ "jobs": "all", "jobId": 2 });
        assert!(serde_json::from_value::<runs::RerunBody>(vague).is_err());
        assert_eq!(
            serde_json::from_value::<runs::RerunBody>(json!({ "jobs": "one", "jobId": 2 }))
                .unwrap(),
            runs::RerunBody::One { job_id: 2 }
        );
    }

    /// The backend sends every field, and says so. Only requests can leave some out.
    #[test]
    fn answers_have_no_optional_fields() {
        fn check(value: &Value, name: &str) {
            if let Some(properties) = value.get("properties").and_then(Value::as_object) {
                let required = value["required"].as_array().map_or(0, Vec::len);
                assert_eq!(required, properties.len(), "{name}");
            }
            match value {
                Value::Object(fields) => fields.values().for_each(|value| check(value, name)),
                Value::Array(items) => items.iter().for_each(|value| check(value, name)),
                _ => {}
            }
        }
        let description: Value = serde_json::from_str(&openapi_json()).unwrap();
        let schemas = description["components"]["schemas"].as_object().unwrap();
        for (name, schema) in schemas.iter().filter(|(name, _)| !name.ends_with("Body")) {
            check(schema, name);
        }
        assert_eq!(
            schemas["Page_Run"]["properties"]["items"]["items"],
            json!({ "$ref": "#/components/schemas/Run" })
        );
    }

    #[test]
    fn requests_say_that_other_fields_are_refused() {
        let description: Value = serde_json::from_str(&openapi_json()).unwrap();
        for (name, schema) in description["components"]["schemas"].as_object().unwrap() {
            let variants = schema["oneOf"].as_array().cloned();
            for each in variants.unwrap_or_else(|| vec![schema.clone()]) {
                if name.ends_with("Body") {
                    assert_eq!(each["additionalProperties"], json!(false), "{name}");
                }
            }
        }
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
        let full = |text: &str| common::FullName::try_from(text.to_owned());
        assert!(full("acme/web").is_ok());
        for bad in ["acme", "acme/web/x", "../web", "acme/..", "../../x"] {
            assert!(full(bad).is_err(), "{bad}");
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
