//! Public, deployment-bound GitHub App identity. No credentials enter task data.
use super::{PublicationCommand, github_repository};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppBinding {
    pub workspace_id: String,
    pub catalog_repository_id: String,
    pub repository: String,
    pub bot_login: String,
    pub bot_user_id: String,
}

impl AppBinding {
    #[must_use]
    pub fn email(&self) -> String {
        format!(
            "{}+{}@users.noreply.github.com",
            self.bot_user_id, self.bot_login
        )
    }
    #[must_use]
    pub fn matches(&self, workspace: &str, repository: &str, catalog: &str) -> bool {
        self.workspace_id == workspace
            && self.repository == repository
            && self.catalog_repository_id == catalog
    }
    fn valid(&self) -> bool {
        [&self.workspace_id, &self.catalog_repository_id]
            .into_iter()
            .all(|id| {
                uuid::Uuid::parse_str(id)
                    .is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == *id)
            })
            && github_repository(&self.repository).as_ref() == Some(&self.repository)
            && self.bot_login.strip_suffix("[bot]").is_some_and(|slug| {
                !slug.is_empty()
                    && slug.len() <= 100
                    && slug
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            && self
                .bot_user_id
                .parse::<u64>()
                .is_ok_and(|id| id > 0 && id.to_string() == self.bot_user_id)
    }
}

/// Parse the same explicit allowlist at admission and in the publisher.
/// # Errors
/// Reject malformed, duplicate or ambiguous routes before admitting any work.
pub fn targets(value: &str) -> Result<Vec<AppBinding>, std::io::Error> {
    let targets: Vec<AppBinding> = serde_json::from_str(value)
        .map_err(|_| std::io::Error::other("invalid publication targets"))?;
    let mut urls = BTreeSet::new();
    let mut ids = BTreeSet::new();
    if !(1..=16).contains(&targets.len())
        || targets.iter().any(|b| {
            !b.valid()
                || !ids.insert((&b.workspace_id, &b.catalog_repository_id))
                || !urls.insert((&b.workspace_id, b.repository.to_ascii_lowercase()))
        })
    {
        return Err(std::io::Error::other(
            "invalid or duplicate publication binding",
        ));
    }
    Ok(targets)
}

impl PublicationCommand {
    /// Approval covers all stable publication inputs. Admission owns the issue time and expiry.
    /// # Errors
    /// Cannot serialize retained command data.
    pub fn review_digest(&self) -> Result<String, serde_json::Error> {
        let mut stable = self.clone();
        stable.commit_timestamp = 0;
        stable.deadline_seconds = 0;
        Ok(crate::task_execution::digest(&serde_json::to_vec(&stable)?))
    }

    #[must_use]
    pub fn signed_message(&self) -> String {
        format!(
            "{}\n\nSigned-off-by: {} <{}>\nai-generated: true\n",
            self.title, self.author_name, self.author_email
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding() -> AppBinding {
        AppBinding {
            workspace_id: "11111111-1111-4111-8111-111111111111".into(),
            catalog_repository_id: "22222222-2222-4222-8222-222222222222".into(),
            repository: "https://github.com/example/tool.git".into(),
            bot_login: "example-app[bot]".into(),
            bot_user_id: "1234".into(),
        }
    }
    #[test]
    fn only_explicit_workspace_repository_pairs_are_authorized()
    -> Result<(), Box<dyn std::error::Error>> {
        let first = binding();
        let mut second = first.clone();
        second.repository = "https://github.com/example/other.git".into();
        let parse =
            |a: &AppBinding, b: &AppBinding| targets(&serde_json::json!([a, b]).to_string());
        assert!(parse(&first, &second).is_err());
        second.catalog_repository_id = "33333333-3333-4333-8333-333333333333".into();
        assert_eq!(parse(&first, &second)?.len(), 2);
        assert!(!first.matches(
            &first.workspace_id,
            &second.repository,
            &first.catalog_repository_id
        ));
        second.repository = first.repository.clone();
        assert!(parse(&first, &second).is_err());
        second.bot_login = "human".into();
        assert!(!second.valid());
        Ok(())
    }
    #[test]
    fn changing_approved_bot_or_destination_invalidates_review() -> Result<(), serde_json::Error> {
        let mut command = PublicationCommand {
            app: Some(binding()),
            ..Default::default()
        };
        let before = command.review_digest()?;
        command.deadline_seconds = 500;
        command.commit_timestamp = 123;
        assert_eq!(before, command.review_digest()?);
        command.author_email = "other".into();
        assert_ne!(before, command.review_digest()?);
        command.author_email.clear();
        command.branch = "other".into();
        assert_ne!(before, command.review_digest()?);
        Ok(())
    }
}
