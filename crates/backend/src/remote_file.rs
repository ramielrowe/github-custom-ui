//! Reads parts of a file that GitHub keeps outside its API.

use crate::{
    error::{ApiError, ErrorCode},
    github::{GitHub, GitHubError},
};
use rawzip::ReaderAt;
use reqwest::{
    Response, StatusCode,
    header::{CONTENT_RANGE, CONTENT_TYPE, RANGE},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

/// For everything that is read from one file.
const TIMEOUT: Duration = Duration::from_secs(60);

/// How much is fetched at first. Later parts are larger, so that a large file needs few requests.
const SMALLEST_PART: u64 = 128 * 1024;
const LARGEST_PART: u64 = 2 * 1024 * 1024;

/// How much can be fetched from one file, because a bad archive could lead through it without end.
const MOST: u64 = 25 * 1024 * 1024;

struct Part {
    start: u64,
    bytes: Vec<u8>,
}

/// What has happened so far.
struct Progress {
    /// The latest ones, which are enough because files are mostly read in order.
    parts: VecDeque<Part>,
    next_part: u64,
    fetched: u64,
    failure: Option<ApiError>,
}

/// It can be read only where blocking is allowed, because zip libraries do not wait for a network.
pub struct RemoteFile {
    github: GitHub,
    /// It works without a token, so it is a secret.
    address: String,
    pub content_type: String,
    pub size: u64,
    deadline: Instant,
    progress: RefCell<Progress>,
}

impl RemoteFile {
    /// Opens an address that GitHub gave for a file. Gives nothing if there is no such file.
    pub async fn open(github: GitHub, address: String) -> Result<Option<Self>, GitHubError> {
        let deadline = Instant::now() + TIMEOUT;
        let response = get(&github, &address, 0, SMALLEST_PART, deadline).await?;
        let status = response.status();
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Ok(None);
        }
        let header = |name| response.headers().get(name).and_then(|text| text.to_str().ok());
        let content_type = header(CONTENT_TYPE).unwrap_or_default().to_owned();
        let (size, bytes) = if status == StatusCode::RANGE_NOT_SATISFIABLE {
            // Even the first byte does not exist.
            (0, Vec::new())
        } else {
            let size = whole_size(&response, 0)?;
            (size, read(response, size.min(SMALLEST_PART)).await?)
        };
        let progress = Progress {
            fetched: bytes.len() as u64,
            parts: VecDeque::from([Part { start: 0, bytes }]),
            next_part: SMALLEST_PART,
            failure: None,
        };
        let progress = RefCell::new(progress);
        Ok(Some(Self { github, address, content_type, size, deadline, progress }))
    }

    /// Why the latest part could not be fetched, if reading failed because of that.
    pub fn failure(&self) -> Option<ApiError> {
        self.progress.borrow_mut().failure.take()
    }

    fn fetch(&self, offset: u64) -> Result<Part, ApiError> {
        let (length, fetched) = {
            let progress = self.progress.borrow();
            (progress.next_part, progress.fetched)
        };
        // An archive is read from its end, so there the part before is needed too.
        let start = offset.min(self.size.saturating_sub(length));
        let length = length.min(self.size - start);
        if fetched + length > MOST {
            let message = "Too much of the artifact would have to be read for this";
            return Err(ApiError::new(ErrorCode::TooLarge, message));
        }
        let bytes: Result<_, GitHubError> = Handle::current().block_on(async {
            let response = get(&self.github, &self.address, start, length, self.deadline).await?;
            whole_size(&response, start)?;
            read(response, length).await
        });
        let bytes = bytes.map_err(ApiError::from)?;
        Ok(Part { start, bytes })
    }
}

async fn get(
    github: &GitHub,
    address: &str,
    start: u64,
    length: u64,
    deadline: Instant,
) -> Result<Response, GitHubError> {
    let left = deadline.saturating_duration_since(Instant::now());
    // GitHub's storage ignores a range that counts from the end, so it is always given like this.
    let range = format!("bytes={start}-{}", start + length - 1);
    Ok(github.download(address, left).header(RANGE, range).send().await?)
}

/// The size of the whole file, if the answer is the part from `start` on.
fn whole_size(response: &Response, start: u64) -> Result<u64, GitHubError> {
    let status = response.status();
    if status != StatusCode::PARTIAL_CONTENT {
        return Err(GitHubError::Unavailable(format!("a download of a part answered {status}")));
    }
    let range = response.headers().get(CONTENT_RANGE).and_then(|range| range.to_str().ok());
    range
        .and_then(|range| range.strip_prefix(&format!("bytes {start}-"))?.split_once('/'))
        .and_then(|(_, size)| size.parse().ok())
        .ok_or_else(|| GitHubError::Unexpected("a download gave another part".into()))
}

async fn read(mut response: Response, length: u64) -> Result<Vec<u8>, GitHubError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > length {
            break;
        }
    }
    if bytes.len() as u64 != length {
        return Err(GitHubError::Unexpected("a download has the wrong length".into()));
    }
    Ok(bytes)
}

impl ReaderAt for RemoteFile {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        if offset >= self.size || buffer.is_empty() {
            return Ok(0);
        }
        let copy = |part: &Part, buffer: &mut [u8]| {
            let from = usize::try_from(offset.checked_sub(part.start)?).ok()?;
            let bytes = part.bytes.get(from..).filter(|bytes| !bytes.is_empty())?;
            let length = bytes.len().min(buffer.len());
            buffer[..length].copy_from_slice(&bytes[..length]);
            Some(length)
        };
        let known = self.progress.borrow().parts.iter().find_map(|part| copy(part, buffer));
        if let Some(length) = known {
            return Ok(length);
        }
        let result = self.fetch(offset);
        let mut progress = self.progress.borrow_mut();
        match result {
            Ok(part) => {
                let length = copy(&part, buffer).ok_or(io::ErrorKind::UnexpectedEof)?;
                progress.fetched += part.bytes.len() as u64;
                progress.next_part = (2 * progress.next_part).min(LARGEST_PART);
                progress.parts.push_front(part);
                progress.parts.truncate(2);
                Ok(length)
            }
            Err(error) => {
                progress.failure = Some(error);
                Err(io::Error::other("the download failed"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::GitHubUrls;
    use axum::{Router, http::HeaderMap, response::IntoResponse, routing::get};

    /// A server for files, where some addresses misbehave.
    async fn serve(size: usize) -> impl Fn(&str) -> String {
        let content: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
        let part = move |headers: &HeaderMap| {
            let range = headers[RANGE.as_str()].to_str().unwrap().strip_prefix("bytes=").unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let start: usize = start.parse().unwrap();
            (start, content[start..size.min(end.parse::<usize>().unwrap() + 1)].to_vec())
        };
        let answer = move |start: usize, bytes: Vec<u8>| {
            let range = format!("bytes {start}-{}/{size}", start + bytes.len() - 1);
            (StatusCode::PARTIAL_CONTENT, [(CONTENT_RANGE, range)], bytes).into_response()
        };
        let (good, breaks, short) = (part.clone(), part.clone(), part.clone());
        let router = Router::new()
            .route(
                "/good",
                get(async move |headers: HeaderMap| {
                    let (start, bytes) = good(&headers);
                    answer(start, bytes)
                }),
            )
            .route(
                "/breaks",
                get(async move |headers: HeaderMap| match breaks(&headers) {
                    (0, bytes) => answer(0, bytes),
                    _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                }),
            )
            .route(
                "/short",
                get(async move |headers: HeaderMap| {
                    let (start, mut bytes) = short(&headers);
                    bytes.pop();
                    answer(start, bytes)
                }),
            )
            .route(
                "/other",
                get(async move |headers: HeaderMap| {
                    let (start, bytes) = part(&headers);
                    answer(start + 1, bytes)
                }),
            )
            .route("/whole", get(async || "everything"))
            .route("/expired", get(async || StatusCode::FORBIDDEN));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        move |path| format!("{base}/{path}?secret")
    }

    async fn open(address: String) -> Result<Option<RemoteFile>, GitHubError> {
        RemoteFile::open(GitHub::new(GitHubUrls::default()), address).await
    }

    #[tokio::test]
    async fn any_part_can_be_read() {
        const SIZE: usize = 5_000_000;
        let address = serve(SIZE).await;
        let file = open(address("good")).await.unwrap().unwrap();
        assert_eq!(file.size, SIZE as u64);
        let check = move || {
            for start in [SIZE - 10, 0, 3_000_000, 200_000, SIZE - 300_000, 131_071] {
                let mut bytes = vec![0; 200_000.min(SIZE - start)];
                file.read_exact_at(&mut bytes, start as u64).unwrap();
                let right = |(index, byte): (usize, &u8)| *byte == ((start + index) % 251) as u8;
                assert!(bytes.iter().enumerate().all(right), "from {start}");
            }
            assert_eq!(file.read_at(&mut [0; 9], SIZE as u64).unwrap(), 0);
            assert_eq!(file.read_at(&mut [0; 9], u64::MAX).unwrap(), 0);
            assert!(file.failure().is_none());

            // Going back and forth fetches the same parts again, which has to end.
            let failed = (0..100).any(|round| {
                file.read_at(&mut [0; 9], [0, 2_500_000, 4_900_000][round % 3]).is_err()
            });
            assert!(failed && file.progress.borrow().fetched <= MOST);
            assert_eq!(file.failure().unwrap().code, ErrorCode::TooLarge);
        };
        tokio::task::spawn_blocking(check).await.unwrap();
    }

    #[tokio::test]
    async fn a_wrong_answer_is_noticed() {
        let address = serve(1_000_000).await;
        for path in ["short", "other", "whole", "expired"] {
            let error = open(address(path)).await.err().unwrap();
            assert!(!error.to_string().contains("secret"), "{error}");
        }
        assert!(open(address("nothing")).await.unwrap().is_none());

        let file = open(address("breaks")).await.unwrap().unwrap();
        let check = move || {
            assert!(file.read_at(&mut [0; 9], 500_000).is_err());
            assert_eq!(file.failure().unwrap().code, ErrorCode::GithubUnavailable);
        };
        tokio::task::spawn_blocking(check).await.unwrap();
    }
}
