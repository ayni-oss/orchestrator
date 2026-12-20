//! Stream a conversation from its last acknowledged cursor, including resumable faults.
use super::{ApiError, Gateway, error_body, v1};
use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
};
use futures_util::{Stream, StreamExt as _};
use std::{convert::Infallible, pin::Pin, time::Duration};
use tonic::Status;

type EventStream = Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;

pub(super) async fn watch(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(mut request): Query<v1::WatchConversationRequest>,
) -> Result<Response, ApiError> {
    let permit = gateway
        .watches
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::from(Status::resource_exhausted("gateway watch limit")))?;
    if let Some(value) = headers.get("last-event-id") {
        let value = value
            .to_str()
            .map_err(|_| ApiError::from(Status::invalid_argument("invalid cursor")))?;
        if value.len() > 4096 {
            return Err(ApiError::from(Status::invalid_argument("invalid cursor")));
        }
        request.after_cursor = Some(value.to_owned());
    }
    let mut client = gateway.conversations();
    let upstream =
        tokio::time::timeout(Duration::from_secs(10), client.watch_conversation(request)).await;
    let stream: EventStream = match upstream {
        Ok(Ok(response)) => Box::pin(async_stream::stream! {
            let _permit = permit;
            let mut upstream = response.into_inner();
            while let Some(frame) = upstream.next().await {
                match frame {
                    Ok(frame) => match frame_event(&frame) {
                        Ok(event) => yield Ok(event),
                        Err(error) => { yield Ok(fault(&error)); break; }
                    },
                    Err(error) => { yield Ok(fault(&error)); break; }
                }
            }
        }),
        result => {
            let error = match result {
                Ok(Err(error)) => error,
                _ => Status::deadline_exceeded("watch connection timed out"),
            };
            Box::pin(futures_util::stream::once(async move {
                let _permit = permit;
                Ok(fault(&error))
            }))
        }
    };
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}

fn frame_event(frame: &v1::WatchConversationResponse) -> Result<Event, Status> {
    let mut event = Event::default()
        .event("frame")
        .json_data(frame)
        .map_err(|_| Status::internal("frame encoding failed"))?;
    let cursor = match &frame.frame {
        Some(v1::watch_conversation_response::Frame::Snapshot(value)) => Some(&value.resume_cursor),
        Some(v1::watch_conversation_response::Frame::Update(value)) => Some(&value.cursor),
        _ => None,
    };
    if let Some(cursor) = cursor {
        event = event.id(cursor);
    }
    Ok(event)
}

fn fault(status: &Status) -> Event {
    Event::default()
        .event("fault")
        .data(error_body(status).to_string())
}
