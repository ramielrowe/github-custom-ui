use super::{Answer, Failure, PageQuery, access::Caller, counted, only};
use crate::{Simulator, state::Level};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<Simulator> {
    Router::new()
        .route("/user", get(user))
        .route("/user/installations", get(installations))
        .route("/user/installations/{id}/repositories", get(installation_repos))
        .route("/orgs/{org}/teams/{team}/memberships/{login}", get(team_membership))
        .route("/repos/{owner}/{repo}", get(repo))
        .route("/repos/{owner}/{repo}/branches", get(branches))
        .route("/repos/{owner}/{repo}/commits/{reference}", get(commit))
        .route("/repos/{owner}/{repo}/contents/{*path}", get(contents))
}

async fn user(State(simulator): State<Simulator>, caller: Caller) -> Json<Value> {
    Json(simulator.with(|state| state.user_json(caller.user(state))))
}

async fn installations(
    State(simulator): State<Simulator>,
    caller: Caller,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let app = &state.apps[&caller.app];
        // GitHub lists it only for people who can see at least one of its repos.
        let visible = state
            .repos
            .values()
            .any(|repo| app.reaches(&repo.name) && repo.access.contains_key(&caller.login));
        let items = if visible { vec![state.installation_json(app)] } else { Vec::new() };
        Ok(counted(&page, &state.urls.api, &uri, "installations", items))
    })
}

async fn installation_repos(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path(id): Path<u64>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let app = &state.apps[&caller.app];
        if app.installation.as_ref().is_none_or(|installation| installation.id != id) {
            return Err(Failure::not_found());
        }
        let repos = state
            .repos
            .values()
            .filter(|repo| app.reaches(&repo.name) && repo.access.contains_key(&caller.login));
        let items = repos.map(|repo| state.repo_json(repo, Some(&caller.login))).collect();
        Ok(counted(&page, &state.urls.api, &uri, "repositories", items))
    })
}

async fn team_membership(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((org, team, login)): Path<(String, String, String)>,
) -> Answer {
    simulator.with(|state| {
        caller.check_app(state, "members", Level::Read)?;
        if state.apps[&caller.app].installation.is_none() {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                "Resource not accessible by integration",
            ));
        }
        let same = |known: &str, wanted: &str| known.eq_ignore_ascii_case(wanted);
        let mut teams = state.teams.iter().filter(|_| same(&state.org.login, &org));
        let members = teams.find(|(slug, _)| same(slug, &team)).map(|(_, members)| members);
        let member =
            members.and_then(|members| members.iter().find(|(known, _)| same(known, &login)));
        let (login, accepted) = member.ok_or_else(Failure::not_found)?;
        let url = format!("{}/orgs/{org}/teams/{team}/memberships/{login}", state.urls.api);
        let status = if *accepted { "active" } else { "pending" };
        Ok(Json(json!({ "url": url, "role": "member", "state": status })))
    })
}

async fn repo(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): Path<(String, String)>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "metadata")?;
        Ok(Json(state.repo_json(repo, Some(&caller.login))))
    })
}

async fn branches(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<PageQuery>,
) -> Answer<Response> {
    only(&uri, &[])?;
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "contents")?;
        let branches = repo.branches.iter();
        let items: Vec<_> = branches
            .map(|(branch, sha)| json!({ "name": branch, "commit": { "sha": sha }, "protected": false }))
            .collect();
        let (headers, items) = page.cut(&state.urls.api, &uri, items);
        Ok((headers, Json(items)).into_response())
    })
}

async fn commit(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, reference)): Path<(String, String, String)>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "contents")?;
        let commit = repo.commit(&reference).ok_or_else(|| {
            Failure::unprocessable(format!("No commit found for SHA: {reference}"))
        })?;
        Ok(Json(state.commit_json(repo, commit)))
    })
}

#[derive(Deserialize)]
struct ContentsQuery {
    r#ref: Option<String>,
}

/// Reads a file.
async fn contents(
    State(simulator): State<Simulator>,
    caller: Caller,
    Path((owner, name, path)): Path<(String, String, String)>,
    Query(query): Query<ContentsQuery>,
) -> Answer {
    simulator.with(|state| {
        let repo = caller.read(state, (&owner, &name), "contents")?;
        let commit = repo.commit(query.r#ref.as_deref().unwrap_or(&repo.default_branch));
        let folder = format!("{path}/");
        if commit.is_some_and(|commit| commit.files.keys().any(|file| file.starts_with(&folder))) {
            return Err(Failure::unsupported("reading a folder"));
        }
        let text =
            commit.and_then(|commit| commit.files.get(&path)).ok_or_else(Failure::not_found)?;
        // GitHub breaks the text into lines, which strict base64 decoders refuse.
        let encoded = STANDARD.encode(text);
        let lines = encoded.as_bytes().chunks(60).map(|line| String::from_utf8_lossy(line) + "\n");
        Ok(Json(json!({
            "type": "file",
            "encoding": "base64",
            "size": text.len(),
            "name": path.rsplit('/').next(),
            "path": path,
            "content": lines.collect::<String>(),
        })))
    })
}
