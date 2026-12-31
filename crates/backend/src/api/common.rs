use crate::sessions::Account;
use serde::{Deserialize, Serialize};
use url::Url;
use utoipa::{IntoParams, ToSchema};

/// Text that is checked when it arrives, so the rest of the backend can rely on its form.
macro_rules! checked_text {
    ($(#[$meta:meta])* $name:ident, $pattern:literal, $check:expr) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
        #[serde(try_from = "String")]
        #[schema(value_type = String, pattern = $pattern)]
        pub struct $name(String);

        impl TryFrom<String> for $name {
            type Error = &'static str;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                let check: fn(&str) -> bool = $check;
                if check(&text) { Ok(Self(text)) } else { Err(concat!("expected text matching ", $pattern)) }
            }
        }

        impl std::ops::Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }
    };
}

fn is_name(text: &str) -> bool {
    !matches!(text, "" | "." | "..")
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

checked_text!(
    /// The name of an owner or a repo. It is safe to put in a GitHub address.
    Name,
    r"^(?!\.{1,2}$)[A-Za-z0-9._-]+$",
    is_name
);

checked_text!(
    /// A repo, written as `owner/name`.
    FullName,
    r"^(?!\.{1,2}/)[A-Za-z0-9._-]+/(?!\.{1,2}$)[A-Za-z0-9._-]+$",
    |text| text.split_once('/').is_some_and(|(owner, name)| is_name(owner) && is_name(name))
);

checked_text!(
    /// A full commit SHA.
    Sha,
    "^[0-9a-f]{40}$",
    |text| text.len() == 40 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
);

/// A web address that is safe to use as a link. Some come from what people wrote on GitHub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[schema(value_type = String, format = Uri)]
pub struct Link(Url);

impl Link {
    /// Gives nothing for anything but http and https, such as a `javascript:` address.
    pub fn new(text: &str) -> Option<Self> {
        Url::parse(text).ok().filter(|url| matches!(url.scheme(), "http" | "https")).map(Self)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Path)]
pub struct RepoRef {
    pub owner: Name,
    pub name: Name,
}

impl RepoRef {
    pub fn full_name(&self) -> String {
        format!("{}/{}", &*self.owner, &*self.name)
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: u64,
    pub login: String,
    pub avatar_url: Link,
}

impl Person {
    /// GitHub gives nobody when the account was deleted.
    pub fn from_github(account: Option<Account>) -> Option<Self> {
        let Account { id, login, avatar_url } = account?;
        Some(Self { id, login, avatar_url: Link::new(&avatar_url)? })
    }
}

/// One part of a list. If the list changes in the meantime, an item can also be in the next part.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Pass it as `cursor` to get the next part. Null at the end. Its content has no meaning to callers.
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct PageQuery {
    /// From `nextCursor` of the part before. Leave it out for the first part.
    pub cursor: Option<String>,
}

/// Whether this person can do something now.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Permission {
    pub allowed: bool,
    /// Why not, written for the person. Null when it is allowed.
    pub reason: Option<String>,
}

impl Permission {
    /// Allowed if there is no reason against it.
    pub fn unless(reason: Option<String>) -> Self {
        Self { allowed: reason.is_none(), reason }
    }
}
