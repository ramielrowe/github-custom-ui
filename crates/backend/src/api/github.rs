use super::repo_api::{encode, is_served};
use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorCode},
    extract::Query,
    sessions::SignedIn,
};
use axum::Json;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::form_urlencoded;
use utoipa::{IntoParams, ToSchema};

/// What `/github` can read, besides being limited to the organization. `*` stands for one part of the
/// path, `{ref}` for one that can have encoded slashes in it, and `**` for all the rest.
///
/// An address that answers with a file, a redirect or a token does not belong here.
const ALLOWED: &[&str] = &[
    "/orgs/{org}/members",
    "/orgs/{org}/teams",
    "/orgs/{org}/teams/*/members",
    "/repos/{org}/*",
    "/repos/{org}/*/branches",
    "/repos/{org}/*/branches/{ref}",
    "/repos/{org}/*/commits",
    "/repos/{org}/*/commits/{ref}",
    "/repos/{org}/*/compare/{ref}",
    "/repos/{org}/*/contents",
    "/repos/{org}/*/contents/**",
    "/repos/{org}/*/contributors",
    "/repos/{org}/*/deployments/*",
    "/repos/{org}/*/deployments/*/statuses",
    "/repos/{org}/*/environments",
    "/repos/{org}/*/environments/{ref}",
    "/repos/{org}/*/environments/{ref}/deployment-branch-policies",
    "/repos/{org}/*/languages",
    "/repos/{org}/*/pulls",
    "/repos/{org}/*/pulls/*",
    "/repos/{org}/*/readme",
    "/repos/{org}/*/releases",
    "/repos/{org}/*/releases/*",
    "/repos/{org}/*/releases/tags/{ref}",
    "/repos/{org}/*/tags",
    "/repos/{org}/*/topics",
];

/// Fields in which GitHub sends something that works like a token.
const SECRET_FIELDS: [&str; 2] = ["download_url", "temp_clone_token"];

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct GitHubQuery {
    /// A path on api.github.com with its query, such as `/repos/acme/web/releases?per_page=5`.
    pub path: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitHubData {
    /// GitHub's answer. Only `download_url` and `temp_clone_token` are null, because they can hold a
    /// token.
    pub data: serde_json::Value,
    /// The `path` of the next page, when GitHub says there is one.
    pub next_path: Option<String>,
}

/// Splits a path into its decoded parts. Gives nothing for one that could mean another address than
/// it seems to.
fn split(path: &str) -> Option<Vec<String>> {
    let parts = path.strip_prefix('/')?.split('/').map(|part| {
        let part = percent_decode_str(part).decode_utf8().ok()?.into_owned();
        // A name of a branch can have slashes in it, which are encoded.
        let harmless = |piece: &str| !matches!(piece, "" | "." | "..");
        (part.split(['/', '\\']).all(harmless) && !part.contains(char::is_control)).then_some(part)
    });
    parts.collect()
}

fn fits(pattern: &str, parts: &[String], state: &AppState) -> bool {
    let mut parts = parts.iter();
    for wanted in pattern.split('/').skip(1) {
        if wanted == "**" {
            return parts.len() > 0;
        }
        let Some(part) = parts.next() else { return false };
        let fits = match wanted {
            // GitHub could decode a slash, and then take this for a longer path.
            "*" => !part.contains('/'),
            "{ref}" => true,
            "{org}" => is_served(state, part),
            wanted => part == wanted,
        };
        if !fits {
            return false;
        }
    }
    parts.len() == 0
}

fn hide_secrets(data: &mut Value) {
    match data {
        Value::Object(fields) => {
            for (name, value) in fields {
                if SECRET_FIELDS.contains(&name.as_str()) {
                    *value = Value::Null;
                } else {
                    hide_secrets(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(hide_secrets),
        _ => {}
    }
}

/// Read something that this API does not cover. The backend allows only a list of GitHub paths.
#[utoipa::path(get, path = "/github", params(GitHubQuery), responses((status = 200, body = GitHubData)))]
pub async fn read_github(
    person: SignedIn,
    Query(input): Query<GitHubQuery>,
) -> ApiResult<Json<GitHubData>> {
    let (path, query) = input.path.split_once('?').unwrap_or((&input.path, ""));
    let refused = || {
        let message = "This path is not on the list of GitHub paths that can be read here";
        ApiError::new(ErrorCode::InvalidRequest, message)
    };
    let parts = split(path).ok_or_else(refused)?;
    if !ALLOWED.iter().any(|pattern| fits(pattern, &parts, &person.state)) {
        return Err(refused());
    }
    // Written again from its parts, so GitHub gets exactly the address that was checked.
    let path: String = parts.iter().map(|part| format!("/{}", encode(part))).collect();
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form_urlencoded::parse(query.as_bytes()))
        .finish();
    let address = if query.is_empty() { path.clone() } else { format!("{path}?{query}") };
    let (mut data, next) = person.get_page(&address).await?;
    hide_secrets(&mut data);
    Ok(Json(GitHubData { data, next_path: next.map(|query| format!("{path}?{query}")) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_path_means_what_it_seems_to() {
        assert_eq!(split("/repos/acme/web").unwrap(), ["repos", "acme", "web"]);
        assert_eq!(split("/branches/fix%2Fone%20two").unwrap(), ["branches", "fix/one two"]);
        for bad in [
            "",
            "repos",
            "/",
            "//",
            "/a//b",
            "/a/",
            "/a/../b",
            "/a/./b",
            "/a/%2e%2e/b",
            "/a/%2E./b",
            "/a/x%2F..%2Fb",
            "/a/..%5Cb",
            "/a/%5C/b",
            "/a/%00",
            "/a/%ff",
            "/a/x%0Ay",
        ] {
            assert!(split(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn nothing_that_works_like_a_token_is_passed_on() {
        let mut data = json!([{ "download_url": "https://x/?token=1", "a": { "temp_clone_token": "2" }, "b": 3 }]);
        hide_secrets(&mut data);
        assert_eq!(
            data,
            json!([{ "download_url": null, "a": { "temp_clone_token": null }, "b": 3 }])
        );
    }
}
