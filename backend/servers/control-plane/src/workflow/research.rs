//! Source research uses the control plane's read-only catalog grant, never runtime credentials.
use super::{
    RequestContext, WorkflowStore, plans,
    repositories::github::{FrozenSource, Github},
    v1,
};
use ayni_orchestrator_events::{
    research::{Answer, AuthorizedRead, Citation, LIST, Query, READ, SEARCH},
    task_execution::{credential_input, digest},
    task_publication::base_branch,
    v1::RepositorySnapshot,
    workflow::decode_command,
};
use ayni_orchestrator_workflow_postgres::{
    model::CommandReceipt,
    store::{
        provider_calls::AuthorityRequest,
        research::{Admission, Request},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use tonic::{Code, Status};

pub(super) async fn send(
    store: &WorkflowStore,
    message: &v1::SendMessageRequest,
    traceparent: Option<&str>,
    context: &RequestContext,
) -> Result<CommandReceipt, Status> {
    let request = Request {
        scope: plans::scope(
            &message.workspace_id,
            &message.project_id,
            &message.conversation_id,
        ),
        key: &message.idempotency_key,
        content: &message.content,
        repository_id: &message.repository_id,
        branch: &message.branch,
        publication_id: &message.publication_id,
    };
    let mut target = match store
        .research_target(request)
        .await
        .map_err(|e| context.store(&e))?
    {
        Admission::Replay(receipt) => return Ok(receipt),
        Admission::Resolve(target) => target,
    };
    let missing = |_| {
        context.status(
            Code::Unavailable,
            v1::ErrorReason::RepositorySourceUnavailable,
            "Planning source unavailable.",
        )
    };
    let source = store
        .repository_source(
            &target.repo.connection_id,
            target.snapshot.connection_revision,
        )
        .await
        .map_err(|e| context.store(&e))?;
    let branch = base_branch(&target.snapshot.source_ref).ok_or_else(|| missing("branch"))?;
    let (_, commit) = Github::new(&source)
        .map_err(missing)?
        .default_commit(
            target.repo.installation_id,
            target.repo.provider_repository_id,
            &branch,
        )
        .await
        .map_err(missing)?;
    target.snapshot.commit_sha = commit;
    store
        .send_researched(request, &target.snapshot, traceparent)
        .await
        .map_err(|e| context.store(&e))
}

pub(super) fn citation(c: Citation) -> v1::RepositoryCitation {
    v1::RepositoryCitation {
        invocation_id: c.invocation_id,
        repository_id: c.repository_id,
        commit_sha: c.commit_sha,
        path: c.path,
        first_line: c.first_line,
        last_line: c.last_line,
        digest: c.digest,
    }
}

pub async fn answer(store: &WorkflowStore, request: AuthorizedRead) -> Answer {
    let invocation_id = request.query.invocation_id.clone();
    Answer {
        invocation_id,
        output: authorized(store, request).await,
    }
}

async fn authorized(store: &WorkflowStore, request: AuthorizedRead) -> Option<String> {
    let query = request.query;
    let action = Action::parse(&query)?;
    let (_, _, command) = decode_command(&request.command_bytes).ok()?;
    let selected = command.repository?;
    let binding = command.binding?;
    let check = AuthorityRequest {
        action: "poll".into(),
        command_bytes: request.command_bytes,
        ..Default::default()
    };
    let permission = store.session_authority(&check).await.ok()?;
    if !permission.allowed || permission.state != "sending" {
        return None;
    }
    let repo = store.research_repository(&binding, &selected).await.ok()?;
    let credential = store
        .repository_source(&repo.connection_id, selected.connection_revision)
        .await
        .ok()?;
    let github = Github::new(&credential).ok()?;
    let tree = github
        .frozen_source(
            repo.installation_id,
            repo.provider_repository_id,
            &selected.commit_sha,
        )
        .await
        .ok()?;
    let results = action.read(&github, &tree).await?;
    let citations = results
        .iter()
        .map(|item| item.citation(&selected, &query))
        .collect::<Vec<_>>();
    let observations = results
        .into_iter()
        .zip(&citations)
        .map(|(item, source)| json!({"source":source,"result":item.result}))
        .collect::<Vec<_>>();
    let output = serde_json::to_string(&json!({
        "repository": selected.repository,
        "commit": selected.commit_sha,
        "observations": observations
    }))
    .ok()?;
    if output.len() > 32768 {
        return None;
    }
    store
        .retain_research(&binding, &selected, &query, &output, &citations)
        .await
        .ok()?;
    Some(output)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    prefix: String,
    after: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: String,
    first_line: u32,
    last_line: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    prefix: String,
    after: String,
    query: String,
}
enum Action {
    List(Page),
    Read(Read),
    Search(Search),
}

fn path_allowed(path: &str) -> bool {
    path.len() <= 256
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && !credential_input(path)
        && path.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && !segment.eq_ignore_ascii_case(".git")
                && !segment.eq_ignore_ascii_case(".ayni")
        })
}

fn page_allowed(prefix: &str, after: &str) -> bool {
    (prefix.is_empty() || path_allowed(prefix.strip_suffix('/').unwrap_or(prefix)))
        && (after.is_empty() || (path_allowed(after) && after.starts_with(prefix)))
}

impl Action {
    fn parse(query: &Query) -> Option<Self> {
        if !query.valid() {
            return None;
        }
        let args = &query.arguments;
        match query.name.as_str() {
            LIST => {
                let page: Page = serde_json::from_str(args).ok()?;
                page_allowed(&page.prefix, &page.after).then_some(Self::List(page))
            }
            READ => {
                let read: Read = serde_json::from_str(args).ok()?;
                (path_allowed(&read.path)
                    && read.first_line > 0
                    && read.last_line >= read.first_line
                    && read.last_line - read.first_line < 200)
                    .then_some(Self::Read(read))
            }
            SEARCH => {
                let search: Search = serde_json::from_str(args).ok()?;
                (page_allowed(&search.prefix, &search.after)
                    && !search.query.trim().is_empty()
                    && search.query.len() <= 256
                    && !search.query.chars().any(char::is_control))
                .then_some(Self::Search(search))
            }
            _ => None,
        }
    }

    async fn read(self, github: &Github, tree: &FrozenSource) -> Option<Vec<Observation>> {
        match self {
            Self::List(page) => Some(vec![list(&page, tree.files())]),
            Self::Read(read) => {
                let text = blob(github, tree, &read.path).await.ok()??;
                Some(vec![lines(read, &text)?])
            }
            Self::Search(search) => {
                let mut results = Vec::new();
                let mut files = selected(tree.files(), &search.prefix, &search.after).peekable();
                for index in 0..8 {
                    let Some((path, _)) = files.next() else {
                        break;
                    };
                    let text = blob(github, tree, path).await.ok()?;
                    let next = if index == 7 && files.peek().is_some() {
                        path
                    } else {
                        ""
                    };
                    results.push(matches_in(path, text.as_deref(), &search.query, next));
                }
                if results.is_empty() {
                    results.push(Observation::summary(
                        search.prefix.clone(),
                        json!({"matches":[],"next_after":""}),
                    ));
                }
                Some(results)
            }
        }
    }
}

fn selected<'a>(
    files: impl Iterator<Item = (&'a str, usize)> + 'a,
    prefix: &'a str,
    after: &'a str,
) -> impl Iterator<Item = (&'a str, usize)> + 'a {
    files.filter(move |(path, size)| {
        *path > after && path.starts_with(prefix) && path_allowed(path) && *size <= 512 * 1024
    })
}

struct Observation {
    path: String,
    first: u32,
    last: u32,
    result: Value,
}
impl Observation {
    const fn summary(path: String, result: Value) -> Self {
        Self {
            path,
            first: 0,
            last: 0,
            result,
        }
    }
    fn citation(&self, source: &RepositorySnapshot, query: &Query) -> Citation {
        Citation {
            invocation_id: query.invocation_id.clone(),
            repository_id: source.repository_id.clone(),
            commit_sha: source.commit_sha.clone(),
            path: self.path.clone(),
            first_line: self.first,
            last_line: self.last,
            digest: digest(self.result.to_string().as_bytes()),
        }
    }
}

fn list<'a>(page: &'a Page, files: impl Iterator<Item = (&'a str, usize)> + 'a) -> Observation {
    let mut files = selected(files, &page.prefix, &page.after);
    let paths = files
        .by_ref()
        .take(48)
        .map(|(p, n)| json!({"path":p,"bytes":n}))
        .collect::<Vec<_>>();
    let next = if files.next().is_some() {
        paths
            .last()
            .and_then(|v| v["path"].as_str())
            .unwrap_or_default()
    } else {
        ""
    };
    Observation::summary(
        page.prefix.clone(),
        json!({"files":paths,"next_after":next}),
    )
}

async fn blob(
    github: &Github,
    tree: &FrozenSource,
    path: &str,
) -> Result<Option<String>, &'static str> {
    let bytes = github
        .frozen_blob(tree, path)
        .await?
        .ok_or("source_path_missing")?;
    if bytes.contains(&0) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

fn lines(read: Read, text: &str) -> Option<Observation> {
    let lines = text
        .lines()
        .skip(usize::try_from(read.first_line - 1).ok()?)
        .take(usize::try_from(read.last_line - read.first_line + 1).ok()?)
        .collect::<Vec<_>>();
    let count = u32::try_from(lines.len()).ok()?;
    if count == 0 {
        return None;
    }
    Some(Observation {
        path: read.path,
        first: read.first_line,
        last: read.first_line + count - 1,
        result: json!({"lines":lines}),
    })
}

fn matches_in(path: &str, text: Option<&str>, query: &str, next: &str) -> Observation {
    let mut hits = Vec::new();
    let mut first = 0;
    let mut last = 0;
    let mut truncated = false;
    for (index, line) in text.unwrap_or_default().lines().enumerate() {
        let Some(pos) = line.find(query) else {
            continue;
        };
        if hits.len() >= 4 {
            truncated = true;
            break;
        }
        last = u32::try_from(index + 1).unwrap_or_default();
        if first == 0 {
            first = last;
        }
        let begin = line.ceil_char_boundary(pos.saturating_sub(96));
        let end = line.floor_char_boundary((pos + query.len() + 96).min(line.len()));
        hits.push(json!({"line":last,"excerpt":&line[begin..end]}));
    }
    Observation {
        path: path.into(),
        first,
        last,
        result: json!({"matches":hits,"skipped":text.is_none(),"truncated":truncated,"next_after":next}),
    }
}

#[cfg(test)]
mod tests;
