//! Keep the existing browser and CLI JSON shape at the canonical gRPC boundary.
use ayni_orchestrator_api::v1::{
    self, project_conversation_service_client::ProjectConversationServiceClient,
};
use serde::{Deserialize, Serialize};

pub(crate) const INDEPENDENT_CHECKS_REQUIRED: &str = "This attempt has no independent checks. Review a new plan with executable checks and run it before publishing or using it as a dependency.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frozen {
    pub request: v1::StartTaskPublicationRequest,
    pub title: String,
    pub body: String,
    pub repository: String,
    pub source_ref: String,
    pub source_commit: String,
    pub branch: String,
    pub base_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_pr_number: Option<u64>,
    pub author_name: String,
    pub author_email: String,
    pub commit_message: String,
}
/// Read frozen task evidence without authorizing external work.
/// # Errors
/// Rejects missing, incorrectly scoped or ineligible task evidence.
pub async fn review(
    client: &mut ProjectConversationServiceClient<tonic::transport::Channel>,
    selected: v1::GetTaskAttemptRequest,
    key: &str,
) -> Result<Frozen, tonic::Status> {
    let response = client
        .review_task_publication(v1::ReviewTaskPublicationRequest {
            attempt: Some(selected),
            idempotency_key: key.into(),
        })
        .await?
        .into_inner();
    Frozen::try_from(response)
}

impl TryFrom<v1::ReviewTaskPublicationResponse> for Frozen {
    type Error = tonic::Status;

    fn try_from(value: v1::ReviewTaskPublicationResponse) -> Result<Self, Self::Error> {
        Ok(Self {
            request: value
                .request
                .ok_or_else(|| tonic::Status::internal("publication start request missing"))?,
            title: value.title,
            body: value.body,
            repository: value.repository,
            source_ref: value.source_ref,
            source_commit: value.source_commit,
            branch: value.branch,
            base_branch: value.base_branch,
            existing_pr_number: value.existing_pr_number,
            author_name: value.author_name,
            author_email: value.author_email,
            commit_message: value.commit_message,
        })
    }
}
/// Require the reviewed metadata and request to match canonical immutable inputs.
/// # Errors
/// Rejects any edited publication metadata, scope or evidence.
pub fn compare_preview(frozen: &Frozen, canonical: &Frozen) -> Result<(), tonic::Status> {
    if frozen != canonical {
        return Err(tonic::Status::failed_precondition(
            "frozen publication preview differs from immutable reviewed task evidence",
        ));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grpc_review_keeps_the_operator_json_shape() -> Result<(), Box<dyn std::error::Error>> {
        let response = v1::ReviewTaskPublicationResponse {
            request: Some(v1::StartTaskPublicationRequest {
                attempt_id: "attempt".into(),
                idempotency_key: "publish-attempt".into(),
                ..Default::default()
            }),
            base_branch: "alpha".into(),
            existing_pr_number: Some(37),
            ..Default::default()
        };
        let frozen = Frozen::try_from(response)?;
        let json = serde_json::to_value(&frozen)?;
        assert_eq!(json["base_branch"], "alpha");
        assert_eq!(json["existing_pr_number"], 37);
        assert_eq!(json["request"]["attemptId"], "attempt");
        assert_eq!(json["request"]["idempotencyKey"], "publish-attempt");
        // Persisted requests from before signed delivery have no review digest.
        assert!(json["request"].get("expectedPublicationDigest").is_none());
        let prior: v1::StartTaskPublicationRequest =
            serde_json::from_value(json["request"].clone())?;
        assert!(prior.expected_publication_digest.is_empty());
        assert_eq!(serde_json::from_value::<Frozen>(json)?, frozen);
        let first = serde_json::to_value(Frozen {
            existing_pr_number: None,
            ..frozen
        })?;
        assert!(first.get("existing_pr_number").is_none());
        Ok(())
    }

    #[test]
    fn edited_preview_or_reviewed_digests_cannot_authorize_different_publication() {
        let original = Frozen {
            request: v1::StartTaskPublicationRequest::default(),
            title: "feat(tasks): reviewed task".into(),
            body: "approved criteria".into(),
            repository: "https://github.com/example/repo.git".into(),
            source_ref: "refs/heads/alpha".into(),
            source_commit: "a".repeat(40),
            branch: "task/attempt".into(),
            base_branch: "alpha".into(),
            existing_pr_number: None,
            author_name: "Ayni Orchestrator".into(),
            author_email: "orchestrator@ayni.build".into(),
            commit_message: "reviewed commit".into(),
        };
        assert!(compare_preview(&original, &original).is_ok());
        let mut edited = original.clone();
        edited.title = "different title".into();
        assert!(compare_preview(&edited, &original).is_err());
        let mut edited = original.clone();
        edited.body = "different body".into();
        assert!(compare_preview(&edited, &original).is_err());
        let mut edited = original.clone();
        edited.request.expected_quality_digest = "different quality".into();
        assert!(compare_preview(&edited, &original).is_err());
        let mut edited = original.clone();
        edited.repository = "https://github.com/another/repo.git".into();
        assert!(compare_preview(&edited, &original).is_err());
    }
}
