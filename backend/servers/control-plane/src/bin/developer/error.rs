use super::{Value, json, v1};
use prost::Message as _;
use tonic::{Code, Status};

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub(super) struct Error {
    pub code: u8,
    pub message: String,
    reason: String,
    hint: String,
    pub definitive: bool,
}

impl Error {
    fn new(code: u8, message: impl Into<String>, reason: &str, hint: &str) -> Self {
        Self {
            code,
            message: message.into(),
            reason: reason.into(),
            hint: hint.into(),
            definitive: false,
        }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(2, message, "usage", "correct_input")
    }
    pub fn blocked(message: impl Into<String>) -> Self {
        Self::new(3, message, "blocked", "check_prerequisites")
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(4, message, "conflict", "review_again")
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(1, message, "invalid_response", "inspect_receipt")
    }
    pub fn detail(&self) -> Value {
        json!({"error":{"message":self.message,"reason":self.reason,"recovery":self.hint,"exit":self.code}})
    }
}
#[derive(prost::Message)]
struct Rich {
    #[prost(message, repeated, tag = "3")]
    details: Vec<prost_types::Any>,
}

impl From<Status> for Error {
    fn from(status: Status) -> Self {
        let detail = Rich::decode(status.details())
            .ok()
            .and_then(|r| {
                r.details
                    .into_iter()
                    .find(|d| d.type_url == "type.googleapis.com/ayni.orchestrator.v1.ErrorDetail")
            })
            .and_then(|d| v1::ErrorDetail::decode(d.value.as_slice()).ok());
        let code = match status.code() {
            Code::InvalidArgument => 2,
            Code::NotFound
            | Code::PermissionDenied
            | Code::FailedPrecondition
            | Code::ResourceExhausted => 3,
            Code::AlreadyExists | Code::Aborted => 4,
            _ => 5,
        };
        let mut err = Self::new(
            code,
            format!("Workflow request failed ({:?}).", status.code()),
            &format!("{:?}", status.code()),
            "inspect_receipt",
        );
        err.definitive = matches!(
            status.code(),
            Code::InvalidArgument
                | Code::PermissionDenied
                | Code::NotFound
                | Code::FailedPrecondition
                | Code::AlreadyExists
                | Code::Aborted
        );
        if let Some(detail) = detail {
            err.reason = detail.reason().as_str_name().into();
            let hint = detail.recovery_hint();
            if hint != v1::RecoveryHint::Unspecified {
                err.hint = hint.as_str_name().into();
            }
            if matches!(
                hint,
                v1::RecoveryHint::RetrySameCommand | v1::RecoveryHint::InspectReceipt
            ) {
                err.definitive = false;
            }
            if hint == v1::RecoveryHint::ReviewAgain {
                err.code = 4;
            }
            if !detail.message.is_empty() {
                err.message = detail.message;
            }
        }
        err
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new(1, e.to_string(), "io", "check_files")
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::new(1, e.to_string(), "json", "check_input")
    }
}
