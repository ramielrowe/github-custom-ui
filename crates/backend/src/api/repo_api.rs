//! How handlers reach one repo on GitHub as the signed-in person.

use super::common::{Name, Page, RepoRef};
use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorCode},
    sessions::SignedIn,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, Response};
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::form_urlencoded;

/// Everything but the characters that never need encoding.
const ENCODED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// Makes text safe as one segment of a path.
pub fn encode(segment: &str) -> String {
    utf8_percent_encode(segment, ENCODED).to_string()
}

/// Query parameters without the ones that are not given.
pub fn query(pairs: &[(&str, Option<&str>)]) -> String {
    let given = pairs.iter().filter_map(|(name, value)| Some((name, (*value)?)));
    form_urlencoded::Serializer::new(String::new()).extend_pairs(given).finish()
}

/// This deployment serves one organization. Without this check, people could use it for any public
/// repo on GitHub.
pub fn is_served(state: &AppState, owner: &str) -> bool {
    owner.eq_ignore_ascii_case(&state.settings.organization)
}

/// The page that a cursor stands for. Cursors are GitHub's page numbers.
pub fn page_number(cursor: Option<&str>) -> ApiResult<u32> {
    let Some(cursor) = cursor else { return Ok(1) };
    let number = cursor.parse().ok().filter(|number| *number > 0);
    number.ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, "The cursor is not valid"))
}

/// The cursor for the page that GitHub's link leads to.
pub fn cursor(next: Option<String>) -> Option<String> {
    let next = next?;
    let mut pairs = form_urlencoded::parse(next.as_bytes());
    pairs.find(|(name, _)| name == "page").map(|(_, page)| page.into_owned())
}

#[derive(Clone)]
pub struct RepoApi {
    pub person: SignedIn,
    pub repo: RepoRef,
}

impl RepoApi {
    pub fn new(person: SignedIn, owner: Name, name: Name) -> ApiResult<Self> {
        if !is_served(&person.state, &owner) {
            let organization = &*person.state.settings.organization;
            let message = format!("Only the repos of {organization} are available here");
            return Err(ApiError::new(ErrorCode::NotFound, message));
        }
        Ok(Self { person, repo: RepoRef { owner, name } })
    }

    fn path(&self, rest: &str) -> String {
        format!("/repos/{}/{}{rest}", &*self.repo.owner, &*self.repo.name)
    }

    /// `rest` is the part of the path after the repo.
    pub async fn get<T: DeserializeOwned>(&self, rest: &str) -> ApiResult<T> {
        self.person.get(&self.path(rest)).await
    }

    /// Reads one page of a list. GitHub's answer has to be a `List`, which can be a wrapper around
    /// the items.
    pub async fn list<List: DeserializeOwned, T>(
        &self,
        rest: &str,
        filters: &[(&str, Option<&str>)],
        page_size: u32,
        cursor_text: Option<&str>,
        convert: impl FnOnce(List) -> Vec<T>,
    ) -> ApiResult<Page<T>> {
        let page = page_number(cursor_text)?.to_string();
        let size = page_size.to_string();
        let paging = [("per_page", Some(&*size)), ("page", Some(&*page))];
        let path = self.path(&format!("{rest}?{}", query(&[filters, &paging].concat())));
        let (list, next) = self.person.get_page(&path).await?;
        Ok(Page { items: convert(list), next_cursor: cursor(next) })
    }

    /// Changes something. Call it only from the work that is given to `audit::change`.
    pub async fn send(
        &self,
        method: Method,
        rest: &str,
        body: Option<&Value>,
    ) -> ApiResult<Response> {
        let response = self.person.send(method, &self.path(rest), body).await?;
        if response.status().is_redirection() {
            let message = "The repo has another name now. Reload the page and try again";
            return Err(ApiError::new(ErrorCode::Conflict, message));
        }
        Ok(response)
    }

    /// Opens the address that GitHub answers with, for a file that it keeps elsewhere.
    pub async fn location(&self, rest: &str) -> ApiResult<String> {
        let mut path = self.path(rest);
        for _ in 0..4 {
            let response = self.person.send(Method::GET, &path, None).await?;
            // A renamed repo leads to another path of the API first.
            if let Some(new_path) = self.person.state.github.moved_to(&response) {
                path = new_path;
                continue;
            }
            let location = response.headers().get("location").and_then(|text| text.to_str().ok());
            let missing = || ApiError::internal("GitHub gave no address for a download");
            return location.map(str::to_owned).ok_or_else(missing);
        }
        Err(ApiError::internal("GitHub redirected too many times"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_are_page_numbers() {
        assert_eq!(page_number(None).unwrap(), 1);
        assert_eq!(page_number(Some("7")).unwrap(), 7);
        for bad in ["0", "-1", "x", "1&per_page=100"] {
            assert_eq!(page_number(Some(bad)).unwrap_err().code, ErrorCode::InvalidRequest);
        }
        assert_eq!(cursor(Some("per_page=2&page=3".into())).unwrap(), "3");
        assert_eq!(cursor(Some("per_page=2".into())), None);
    }

    #[test]
    fn values_cannot_change_an_address() {
        assert_eq!(encode("a/../b?c#d e%2F"), "a%2F..%2Fb%3Fc%23d%20e%252F");
        let filters = [("branch", Some("x&page=9")), ("event", None), ("sha", Some("a"))];
        assert_eq!(query(&filters), "branch=x%26page%3D9&sha=a");
    }
}
