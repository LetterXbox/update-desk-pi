//! Request bodies and path parameters.
//!
//! axum's `Json`, `Form` and `Path` rejections quote the offending value or
//! field name and are traced with it, and any of them can carry a key or a
//! password typed into the wrong place. Every owner route parses through
//! these extractors instead: the same parsing, but every failure answers a
//! fixed message and logs nothing about it (reviews P31-C1, P32-C5).

use axum::body::Bytes;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

const INVALID: &str = "The request body is not valid for this action";

/// A refused body: a fixed message, nothing from the request.
pub(crate) struct BodyRejection(StatusCode);

impl IntoResponse for BodyRejection {
    fn into_response(self) -> Response {
        (self.0, axum::Json(serde_json::json!({ "error": INVALID }))).into_response()
    }
}

async fn bytes<S: Send + Sync>(req: Request, state: &S) -> Result<Bytes, BodyRejection> {
    Bytes::from_request(req, state)
        .await
        .map_err(|_| BodyRejection(StatusCode::BAD_REQUEST))
}

/// A JSON body.
pub(crate) struct SecretJson<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for SecretJson<T> {
    type Rejection = BodyRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let b = bytes(req, state).await?;
        serde_json::from_slice(&b)
            .map(SecretJson)
            .map_err(|_| BodyRejection(StatusCode::UNPROCESSABLE_ENTITY))
    }
}

/// A URL-encoded form body.
pub(crate) struct SecretForm<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for SecretForm<T> {
    type Rejection = BodyRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let b = bytes(req, state).await?;
        serde_urlencoded::from_bytes(&b)
            .map(SecretForm)
            .map_err(|_| BodyRejection(StatusCode::UNPROCESSABLE_ENTITY))
    }
}

/// Path parameters (record, host, batch and hold IDs), with the same fixed
/// refusal: a value that does not parse is never quoted (review P32-C5).
pub(crate) struct SafePath<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Send> axum::extract::FromRequestParts<S>
    for SafePath<T>
{
    type Rejection = BodyRejection;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|p| SafePath(p.0))
            .map_err(|_| BodyRejection(StatusCode::BAD_REQUEST))
    }
}
