//! The session can request bounded source reads, but cannot select a repository or a commit.
use serde::{Deserialize, Serialize};

pub const LIST: &str = "list_repository_files";
pub const READ: &str = "read_repository_file";
pub const SEARCH: &str = "search_repository";

#[must_use]
pub fn is_tool(name: &str) -> bool {
    matches!(name, LIST | READ | SEARCH)
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub invocation_id: String,
    pub name: String,
    pub arguments: String,
}

impl Query {
    #[must_use]
    pub fn valid(&self) -> bool {
        is_tool(&self.name)
            && !self.invocation_id.is_empty()
            && self.invocation_id.len() <= 128
            && self
                .invocation_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            && self.arguments.len() <= 4096
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relay {
    pub command_id: String,
    pub command_digest: String,
    pub response: Option<Answer>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub invocation_id: String,
    pub output: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizedRead {
    pub command_bytes: Vec<u8>,
    pub query: Query,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub struct Citation {
    pub invocation_id: String,
    pub repository_id: String,
    pub commit_sha: String,
    pub path: String,
    pub first_line: u32,
    pub last_line: u32,
    pub digest: String,
}
