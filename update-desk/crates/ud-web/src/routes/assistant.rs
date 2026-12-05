//! The assistant panel's API (DESIGN 7.6, 9.4; PLAN Task 19). Messages go
//! through `SecretJson`, and no response quotes one: a refusal is a fixed
//! text.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::Sse;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::assistant::{
    self, BUSY, CHANGED, KEY_IN_MESSAGE, KEY_SHAPED, NOT_CONFIGURED, Outgoing, PanelError,
};
use crate::body::SecretJson;
use crate::errors::WebError;
use crate::{AppState, OwnerSession};

impl IntoResponse for PanelError {
    fn into_response(self) -> Response {
        let body = |s: StatusCode, v: Value| (s, Json(v)).into_response();
        match self {
            PanelError::NotConfigured => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": NOT_CONFIGURED }),
            ),
            PanelError::KeyInMessage => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": KEY_IN_MESSAGE }),
            ),
            PanelError::KeyShaped => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": KEY_SHAPED, "needs_confirmation": true }),
            ),
            PanelError::Empty => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "Write a message first" }),
            ),
            PanelError::Busy => body(StatusCode::CONFLICT, json!({ "error": BUSY })),
            PanelError::DiscoveryOff => body(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({ "error": "Enable discovery for this host first" }),
            ),
            PanelError::Moved => body(
                StatusCode::CONFLICT,
                json!({ "error": crate::routes::discovery::MOVED_START }),
            ),
            PanelError::Suspended => body(
                StatusCode::CONFLICT,
                json!({ "error": ud_store::SUSPENDED }),
            ),
            PanelError::NotTaken => body(
                StatusCode::CONFLICT,
                json!({ "error": "The assistant did not take the discovery request; its session was closed" }),
            ),
            PanelError::Changed => body(StatusCode::CONFLICT, json!({ "error": CHANGED })),
            PanelError::Unavailable(m) => {
                body(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": m }))
            }
            PanelError::Web(e) => e.into_response(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MessageBody {
    text: String,
    /// The owner confirmed sending text that looks like a key.
    #[serde(default)]
    confirm_key_shaped: bool,
}

/// `POST /api/assistant/message`. Runs in a task of its own, so a browser
/// that goes away does not cut a launch or a prompt short.
pub(crate) async fn message(
    State(state): State<AppState>,
    _s: OwnerSession,
    SecretJson(b): SecretJson<MessageBody>,
) -> Result<Json<Value>, PanelError> {
    if b.text.trim().is_empty() {
        return Err(PanelError::Empty);
    }
    let st = state.clone();
    let delivered = tokio::spawn(async move {
        assistant::send(&st, Outgoing::Text(b.text), b.confirm_key_shaped).await
    })
    .await
    .map_err(|_| PanelError::Web(WebError::Internal("assistant message".into())))??;
    Ok(Json(json!({ "conversation": delivered.conversation })))
}

/// `POST /api/assistant/stop`: ends the current run.
pub(crate) async fn stop(
    State(state): State<AppState>,
    _s: OwnerSession,
) -> Result<Json<Value>, PanelError> {
    let st = state.clone();
    let running = tokio::spawn(async move { assistant::stop_run(&st).await })
        .await
        .map_err(|_| PanelError::Web(WebError::Internal("assistant stop".into())))??;
    Ok(Json(json!({ "stopped": running })))
}

/// `POST /api/assistant/end`: ends the session; the next message starts a
/// new conversation.
pub(crate) async fn end(
    State(state): State<AppState>,
    _s: OwnerSession,
) -> Result<Json<Value>, PanelError> {
    let st = state.clone();
    let ended = tokio::spawn(async move { assistant::end_session(&st).await })
        .await
        .map_err(|_| PanelError::Web(WebError::Internal("assistant end".into())))?;
    Ok(Json(json!({ "ended": ended })))
}

/// `GET /api/assistant/transcript`: the latest conversation as stored,
/// with the panel's phase and the sequence number of the last event it
/// reflects. What a browser loads at first and after any gap or reset.
pub(crate) async fn transcript(
    State(state): State<AppState>,
    _s: OwnerSession,
) -> Result<Json<Value>, WebError> {
    Ok(Json(assistant::snapshot(&state)?))
}

/// `GET /api/assistant/stream`: the panel's events, with this connection's
/// own bounded queue (DESIGN 7.6). The stream ends as soon as its session
/// no longer exists (review P124-C2).
pub(crate) async fn stream(State(state): State<AppState>, s: OwnerSession) -> impl IntoResponse {
    let st = state.clone();
    let id_hash = s.id_hash;
    let alive = move || st.0.store.session(&id_hash).ok().flatten().is_some();
    Sse::new(
        state
            .0
            .hub
            .subscribe()
            .into_stream(alive, state.0.panel.keep_alive),
    )
}
