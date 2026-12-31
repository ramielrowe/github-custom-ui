use super::{
    common::{Link, Name, Page},
    repo_api::RepoApi,
    runs::RunPath,
};
use crate::{
    archive::{self, Problem},
    error::{ApiError, ApiResult, ErrorCode},
    extract::{Path, Query},
    remote_file::RemoteFile,
    sessions::SignedIn,
};
use axum::{
    Json,
    http::header::{CONTENT_SECURITY_POLICY, X_CONTENT_TYPE_OPTIONS},
    response::IntoResponse,
};
use chrono::{DateTime, Utc};
use rawzip::ReaderAt;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// The largest file that can be read from an artifact, in bytes.
const LARGEST_FILE: u64 = 10 * 1024 * 1024;

const MOST_FILES: usize = 20_000;

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub created_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub expired: bool,
    /// Downloads the artifact from GitHub.
    pub url: Link,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ArtifactFiles {
    pub files: Vec<ArtifactFile>,
    /// There are more files than the ones listed here.
    pub truncated: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactFile {
    /// Folders are separated by `/`.
    pub path: String,
    /// Unpacked, as the archive says.
    pub size_bytes: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ArtifactQuery {
    /// Only artifacts with exactly this name.
    pub name: Option<String>,
    /// From `nextCursor` of the part before. Leave it out for the first part.
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPath {
    pub owner: Name,
    pub name: Name,
    pub artifact_id: u64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct FileQuery {
    /// The path of a file in the artifact, such as `details/7.json`.
    pub path: String,
}

#[derive(Deserialize)]
struct GitHubArtifact {
    id: u64,
    name: String,
    size_in_bytes: u64,
    created_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    expired: bool,
}

impl From<Problem> for ApiError {
    fn from(problem: Problem) -> Self {
        let (code, message) = match problem {
            Problem::Damaged => (ErrorCode::InvalidRequest, "The artifact's archive is damaged"),
            Problem::Unsupported => {
                let message = "The file is encrypted, or packed in a way that cannot be read here";
                (ErrorCode::InvalidRequest, message)
            }
            Problem::NoSuchFile => (ErrorCode::NotFound, "The artifact has no such file"),
            Problem::TooLarge => {
                (ErrorCode::TooLarge, "The file is too large to be read here. The limit is 10 MB")
            }
        };
        Self::new(code, message)
    }
}

/// List the artifacts of a run. After a new attempt, the ones from before can be gone.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/runs/{runId}/artifacts",
    params(RunPath, ArtifactQuery),
    responses((status = 200, body = Page<Artifact>))
)]
pub async fn list_artifacts(
    person: SignedIn,
    Path(path): Path<RunPath>,
    Query(input): Query<ArtifactQuery>,
) -> ApiResult<Json<Page<Artifact>>> {
    #[derive(Deserialize)]
    struct Artifacts {
        artifacts: Vec<GitHubArtifact>,
    }
    let api = RepoApi::new(person, path.owner, path.name)?;
    let web = &api.person.state.github.urls.web;
    let run = format!("{web}/{}/actions/runs/{}", api.repo.full_name(), path.run_id);
    let convert = |list: Artifacts| {
        let artifacts = list.artifacts.into_iter();
        artifacts
            .filter_map(|artifact| {
                Some(Artifact {
                    id: artifact.id,
                    name: artifact.name,
                    size_bytes: artifact.size_in_bytes,
                    created_at: artifact.created_at,
                    expires_at: artifact.expires_at,
                    expired: artifact.expired,
                    // The API's own address needs a token, and this one works in the browser.
                    url: Link::new(&format!("{run}/artifacts/{}", artifact.id))?,
                })
            })
            .collect()
    };
    let list = format!("/actions/runs/{}/artifacts", path.run_id);
    let filters = [("name", input.name.as_deref())];
    Ok(Json(api.list(&list, &filters, 100, input.cursor.as_deref(), convert).await?))
}

/// What GitHub keeps for an artifact.
struct Content {
    name: String,
    file: RemoteFile,
}

impl Content {
    /// Otherwise it is a single file, which was uploaded as it is and has the artifact's name.
    fn is_archive(&self) -> bool {
        self.file.content_type == "application/zip"
    }

    fn files(&self) -> Result<ArtifactFiles, Problem> {
        if !self.is_archive() {
            let file = ArtifactFile { path: self.name.clone(), size_bytes: self.file.size };
            return Ok(ArtifactFiles { files: vec![file], truncated: false });
        }
        let (files, truncated) = archive::list(&self.file, self.file.size, MOST_FILES)?;
        let convert = |file: archive::File| ArtifactFile { path: file.path, size_bytes: file.size };
        Ok(ArtifactFiles { files: files.into_iter().map(convert).collect(), truncated })
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, Problem> {
        if self.is_archive() {
            return archive::read(&self.file, self.file.size, path, LARGEST_FILE);
        }
        if path != self.name {
            return Err(Problem::NoSuchFile);
        }
        if self.file.size > LARGEST_FILE {
            return Err(Problem::TooLarge);
        }
        let mut bytes = vec![0; usize::try_from(self.file.size).expect("it is not too large")];
        self.file.read_exact_at(&mut bytes, 0).map_err(|_| Problem::Damaged)?;
        Ok(bytes)
    }
}

/// Opens an artifact as the signed-in person, and works on what is in it.
async fn open<T: Send + 'static>(
    person: SignedIn,
    path: ArtifactPath,
    work: impl FnOnce(&Content) -> Result<T, Problem> + Send + 'static,
) -> ApiResult<T> {
    let api = RepoApi::new(person, path.owner, path.name)?;
    let gone = || ApiError::new(ErrorCode::NotFound, "GitHub no longer has this artifact");
    let address = format!("/actions/artifacts/{}", path.artifact_id);
    let GitHubArtifact { name, expired, .. } = api.get(&address).await?;
    if expired {
        return Err(gone());
    }
    let state = &api.person.state;
    // Taken before GitHub gives the address, because that works only for a short time.
    let permit = state.limits.artifact(api.person.person.id).await;
    let address = api.location(&format!("{address}/zip")).await?;
    let file = RemoteFile::open(state.github.clone(), address).await?.ok_or_else(gone)?;
    let work = move || {
        // Kept until the end, even when nobody waits for the answer any more.
        let _permit = permit;
        let content = Content { name, file };
        let result = work(&content);
        // When a download fails, the archive only seems to be damaged.
        content.file.failure().map_or(result.map_err(ApiError::from), Err)
    };
    tokio::task::spawn_blocking(work).await.map_err(ApiError::internal)?
}

/// List the files in an artifact.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/artifacts/{artifactId}/files",
    params(ArtifactPath),
    responses((status = 200, body = ArtifactFiles))
)]
pub async fn list_artifact_files(
    person: SignedIn,
    Path(path): Path<ArtifactPath>,
) -> ApiResult<Json<ArtifactFiles>> {
    open(person, path, Content::files).await.map(Json)
}

/// Read one text file from an artifact, of at most 10 MB. The content behind an artifact's ID never
/// changes. The answer is the text itself, so callers of openapi-fetch need `parseAs: "text"`.
#[utoipa::path(
    get,
    path = "/repos/{owner}/{name}/artifacts/{artifactId}/file",
    params(ArtifactPath, FileQuery),
    responses((status = 200, body = String, content_type = "text/plain"))
)]
pub async fn read_artifact_file(
    person: SignedIn,
    Path(path): Path<ArtifactPath>,
    Query(input): Query<FileQuery>,
) -> ApiResult<impl IntoResponse> {
    let bytes = open(person, path, move |content| content.read(&input.path)).await?;
    let mut text = String::from_utf8(bytes).map_err(|_| {
        ApiError::new(ErrorCode::InvalidRequest, "The file is not text in the UTF-8 encoding")
    })?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    // Someone else wrote it, so a browser that opens this address must not run it as a page. Axum
    // sends text as `text/plain`.
    let headers = [(X_CONTENT_TYPE_OPTIONS, "nosniff"), (CONTENT_SECURITY_POLICY, "sandbox")];
    Ok((headers, text))
}
