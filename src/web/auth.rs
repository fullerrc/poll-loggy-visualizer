//! The single place where a request is allowed or refused.
//!
//! Everything is open today. `docs/AUTH.md` describes how an OIDC policy plugs in.

use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;

/// Who is asking. Handlers can read it with `Extension<Principal>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    Anonymous,
}

#[async_trait]
pub trait AccessPolicy: Send + Sync {
    /// Identifies the caller, or returns the response to refuse with: a 401 for API calls or a
    /// redirect to a login page.
    async fn authorize(&self, request: &Parts) -> Result<Principal, Box<Response>>;
}

pub struct AllowEveryone;

#[async_trait]
impl AccessPolicy for AllowEveryone {
    async fn authorize(&self, _request: &Parts) -> Result<Principal, Box<Response>> {
        Ok(Principal::Anonymous)
    }
}

pub async fn enforce(
    State(policy): State<Arc<dyn AccessPolicy>>,
    request: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    match policy.authorize(&parts).await {
        Ok(principal) => {
            parts.extensions.insert(principal);
            next.run(Request::from_parts(parts, body)).await
        }
        Err(refusal) => *refusal,
    }
}
