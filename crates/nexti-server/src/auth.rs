//! Bearer tokens and rate limits.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use nexti_store::{Scope, TokenInfo};

use crate::AppState;
use crate::api::ApiError;

/// A fixed one-minute window per token.
pub struct RateLimit {
    per_minute: u32,
    windows: Mutex<HashMap<String, (Instant, u32)>>,
}

impl RateLimit {
    pub fn per_minute(n: u32) -> Self {
        Self {
            per_minute: n,
            windows: Mutex::new(HashMap::new()),
        }
    }

    /// Count a request; on refusal, the seconds until the window resets.
    pub(crate) fn hit(&self, key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let mut w = self.windows.lock().unwrap();
        let entry = w.entry(key.to_owned()).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(60) {
            *entry = (now, 0);
        }
        if entry.1 >= self.per_minute {
            let left = Duration::from_secs(60).saturating_sub(now.duration_since(entry.0));
            return Err(left.as_secs().max(1));
        }
        entry.1 += 1;
        Ok(())
    }
}

/// The token a request was made with, and its collection.
pub struct Auth(pub TokenInfo, pub crate::accounts::Shared);

impl Auth {
    /// The collection this token belongs to.
    pub fn col(&self) -> &crate::accounts::Shared {
        &self.1
    }
}

impl Auth {
    pub fn need(&self, scope: Scope) -> Result<(), ApiError> {
        if self.0.has(scope) {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "this token lacks the {} scope",
                serde_json::to_value(scope)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            )))
        }
    }
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let auth = Self::resolve(parts, state)?;
        state
            .limit
            .hit(&auth.0.id)
            .map_err(ApiError::rate_limited)?;
        Ok(auth)
    }
}

impl Auth {
    /// The token and its collection, without counting the request.
    pub(crate) fn resolve(parts: &Parts, state: &AppState) -> Result<Self, ApiError> {
        let secret = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(|| ApiError::unauthorized("send Authorization: Bearer <token>"))?;
        let (col, token) = state
            .accounts
            .resolve(secret.trim())
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::unauthorized("unknown or revoked token"))?;
        Ok(Auth(token, col))
    }
}

/// Middleware for `/mcp`: a valid token is required (and counted against
/// its rate limit) before any MCP message is handled. Tools check scopes.
pub async fn require_token(
    axum::extract::State(state): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (mut parts, body) = req.into_parts();
    if let Err(e) = Auth::from_request_parts(&mut parts, &state).await {
        let mut r = e.into_response();
        if r.status() == axum::http::StatusCode::UNAUTHORIZED {
            // Points MCP clients at the OAuth metadata so they can sign in.
            let meta = format!(
                "{}/.well-known/oauth-protected-resource",
                crate::oauth::base_url(&parts.headers)
            );
            if let Ok(v) = axum::http::HeaderValue::from_str(&format!(
                "Bearer realm=\"nexti\", resource_metadata=\"{meta}\""
            )) {
                r.headers_mut()
                    .insert(axum::http::header::WWW_AUTHENTICATE, v);
            }
        }
        return r;
    }
    next.run(axum::extract::Request::from_parts(parts, body))
        .await
}
