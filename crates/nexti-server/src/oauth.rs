//! Sign-in: OAuth 2.1 for remote MCP clients (M5.3) and `/v1/auth/login`
//! for Nexti's own apps (M7.1).
//!
//! The server is both the protected resource (`/mcp`) and its own
//! authorization server: clients find it from the `WWW-Authenticate` header
//! on a 401, register themselves (dynamic client registration), send the
//! user to `/oauth/authorize` to sign in and pick what the agent may do,
//! then swap the code (with PKCE, S256 only) for an access token. The access
//! token is an ordinary API token, so it shows in `nexti token list`, can be
//! revoked there, and its writes are proposals unless Auto mode is on.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use nexti_store::Scope;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::api::ApiError;

const CODE_TTL: Duration = Duration::from_secs(600);

#[derive(Default)]
pub struct OAuth {
    clients: Mutex<HashMap<String, Client>>,
    codes: Mutex<HashMap<String, Code>>,
}

#[derive(Clone)]
struct Client {
    name: String,
    redirect_uris: Vec<String>,
}

struct Code {
    client_id: String,
    redirect_uri: String,
    challenge: String,
    user: String,
    scopes: BTreeSet<Scope>,
    client_name: String,
    created: Instant,
}

/// The server's public base URL: `NEXTI_PUBLIC_URL`, else from the request.
pub fn base_url(headers: &HeaderMap) -> String {
    if let Ok(url) = std::env::var("NEXTI_PUBLIC_URL") {
        return url.trim_end_matches('/').to_owned();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("localhost");
    let https = headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|p| p.eq_ignore_ascii_case("https"));
    format!("{}://{host}", if https { "https" } else { "http" })
}

fn random() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Base64url without padding, for PKCE.
fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = [(n >> 18) & 63, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        for c in chars.iter().take(chunk.len() + 1) {
            out.push(A[*c as usize] as char);
        }
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Redirect URIs must be https, or http on this computer (native apps).
fn redirect_ok(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return true;
    }
    ["http://localhost", "http://127.0.0.1", "http://[::1]"]
        .iter()
        .any(|p| {
            lower.strip_prefix(p).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(':') || rest.starts_with('/')
            })
        })
}

const ALL_SCOPES: [Scope; 4] = [Scope::Read, Scope::Add, Scope::Edit, Scope::Review];

fn scope_name(s: Scope) -> &'static str {
    match s {
        Scope::Read => "read",
        Scope::Add => "add",
        Scope::Edit => "edit",
        Scope::Review => "review",
    }
}

fn parse_scopes(s: &str) -> BTreeSet<Scope> {
    s.split([' ', ',', '+']).filter_map(Scope::parse).collect()
}

async fn protected_resource(headers: HeaderMap) -> Json<serde_json::Value> {
    let base = base_url(&headers);
    Json(json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": [base],
        "scopes_supported": ALL_SCOPES.map(scope_name),
        "bearer_methods_supported": ["header"],
        "resource_name": "Nexti",
    }))
}

async fn authorization_server(headers: HeaderMap) -> Json<serde_json::Value> {
    let base = base_url(&headers);
    Json(json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "registration_endpoint": format!("{base}/oauth/register"),
        "scopes_supported": ALL_SCOPES.map(scope_name),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
    }))
}

#[derive(Deserialize)]
struct Registration {
    #[serde(default)]
    redirect_uris: Vec<String>,
    client_name: Option<String>,
}

async fn register(State(s): State<AppState>, Json(r): Json<Registration>) -> Response {
    if r.redirect_uris.is_empty() || !r.redirect_uris.iter().all(|u| redirect_ok(u)) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_redirect_uri",
                "error_description": "redirect URIs must be https, or http on localhost"})),
        )
            .into_response();
    }
    let id = random();
    let name = r
        .client_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "MCP client".into());
    let mut clients = s.oauth.clients.lock().unwrap();
    // Keep the table bounded: registration needs no sign-in.
    if clients.len() > 1000 {
        clients.clear();
    }
    clients.insert(
        id.clone(),
        Client {
            name: name.clone(),
            redirect_uris: r.redirect_uris.clone(),
        },
    );
    (
        StatusCode::CREATED,
        Json(json!({
            "client_id": id,
            "client_name": name,
            "redirect_uris": r.redirect_uris,
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
        })),
    )
        .into_response()
}

#[derive(Deserialize, Clone)]
struct AuthorizeQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    scope: String,
}

#[derive(Deserialize)]
struct AuthorizeForm {
    #[serde(flatten)]
    q: AuthorizeQuery,
    #[serde(default)]
    username: String,
    password: String,
    #[serde(default)]
    read: Option<String>,
    #[serde(default)]
    add: Option<String>,
    #[serde(default)]
    edit: Option<String>,
    #[serde(default)]
    review: Option<String>,
}

/// The client asking, if its request is acceptable.
fn check_request(s: &AppState, q: &AuthorizeQuery) -> Result<Client, String> {
    if q.response_type != "code" {
        return Err("only response_type=code is supported".into());
    }
    if q.code_challenge.is_empty() || q.code_challenge_method != "S256" {
        return Err("PKCE with S256 is required".into());
    }
    if !redirect_ok(&q.redirect_uri) {
        return Err("the redirect URI must be https, or http on localhost".into());
    }
    let clients = s.oauth.clients.lock().unwrap();
    match clients.get(&q.client_id) {
        Some(c) if c.redirect_uris.iter().any(|u| u == &q.redirect_uri) => Ok(c.clone()),
        Some(_) => Err("this redirect URI was not registered for the client".into()),
        // Registrations live in memory: after a restart, accept a public
        // client with a safe redirect URI rather than strand it (PKCE still
        // binds the code to whoever started the flow).
        None => Ok(Client {
            name: "MCP client".into(),
            redirect_uris: vec![q.redirect_uri.clone()],
        }),
    }
}

fn page(s: &AppState, q: &AuthorizeQuery, client: &Client, error: Option<&str>) -> Html<String> {
    let wanted = parse_scopes(&q.scope);
    let wanted = if wanted.is_empty() {
        [Scope::Read, Scope::Add, Scope::Review]
            .into_iter()
            .collect()
    } else {
        wanted
    };
    let hidden: String = [
        ("response_type", &q.response_type),
        ("client_id", &q.client_id),
        ("redirect_uri", &q.redirect_uri),
        ("code_challenge", &q.code_challenge),
        ("code_challenge_method", &q.code_challenge_method),
        ("state", &q.state),
        ("scope", &q.scope),
    ]
    .iter()
    .map(|(k, v)| format!(r#"<input type="hidden" name="{k}" value="{}">"#, esc(v)))
    .collect();
    let single = matches!(*s.accounts, crate::accounts::Accounts::Single { .. });
    let user_field = if single {
        String::new()
    } else {
        r#"<label>User name<input name="username" autocomplete="username" required></label>"#.into()
    };
    let checks: String = ALL_SCOPES
        .iter()
        .map(|sc| {
            let (name, desc) = match sc {
                Scope::Read => ("read", "See your decks, notes and stats"),
                Scope::Add => ("add", "Add notes and decks"),
                Scope::Edit => ("edit", "Edit, move, suspend and undo"),
                Scope::Review => ("review", "Run review sessions with you"),
            };
            format!(
                r#"<label class="check"><input type="checkbox" name="{name}" value="1"{}> {desc}</label>"#,
                if wanted.contains(sc) { " checked" } else { "" }
            )
        })
        .collect();
    let host = q
        .redirect_uri
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("");
    let error = error
        .map(|e| format!(r#"<p class="error">{}</p>"#, esc(e)))
        .unwrap_or_default();
    let disabled = if s.accounts.can_login() {
        String::new()
    } else {
        r#"<p class="error">Sign-in is off on this server. Set NEXTI_PASSWORD and restart it.</p>"#
            .into()
    };
    Html(format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>Sign in to Nexti</title>
<style>
body {{ font: 15px/1.5 system-ui, sans-serif; background: #f6f6f4; color: #1d1d1b; display: grid; place-items: center; min-height: 100vh; margin: 0; }}
main {{ background: #fff; border-radius: 16px; padding: 28px 32px; width: min(420px, 92vw); box-shadow: 0 1px 3px #0001; }}
h1 {{ font-size: 20px; margin: 0 0 4px; }} .muted {{ color: #6b6b66; font-size: 13px; margin: 0 0 18px; }}
label {{ display: block; margin: 12px 0; font-size: 13px; color: #45453f; }}
input[name=username], input[type=password] {{ display: block; width: 100%; box-sizing: border-box; margin-top: 6px; padding: 9px 11px; border: 1px solid #d8d8d2; border-radius: 9px; font: inherit; }}
.check {{ display: flex; gap: 8px; align-items: center; margin: 8px 0; font-size: 14px; color: #1d1d1b; }}
button {{ margin-top: 16px; width: 100%; padding: 11px; border: 0; border-radius: 10px; background: #4f52d8; color: #fff; font: 600 15px system-ui; cursor: pointer; }}
.error {{ color: #b3261e; font-size: 13px; }} .note {{ font-size: 12px; color: #6b6b66; margin-top: 14px; }}
@media (prefers-color-scheme: dark) {{ body {{ background: #161615; color: #ececea; }} main {{ background: #20201e; }} .check {{ color: #ececea; }} label {{ color: #b9b9b3; }} input[name=username], input[type=password] {{ background: #161615; color: #ececea; border-color: #3a3a37; }} }}
</style></head><body><main>
<h1>Connect {client} to Nexti</h1>
<p class="muted">After you sign in it can use your collection through {host}.</p>
{error}{disabled}
<form method="post" action="/oauth/authorize">{hidden}{user_field}
<label>Password<input type="password" name="password" autocomplete="current-password" required></label>
<p class="muted" style="margin:16px 0 4px">Allow it to</p>{checks}
<button type="submit">Sign in and allow</button>
<p class="note">Its changes arrive as proposals you accept in Nexti. You can revoke it any time under API tokens.</p>
</form></main></body></html>"#,
        client = esc(&client.name),
        host = esc(host),
    ))
}

async fn authorize_page(State(s): State<AppState>, Query(q): Query<AuthorizeQuery>) -> Response {
    match check_request(&s, &q) {
        Ok(client) => page(&s, &q, &client, None).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Html(format!("<p>{}</p>", esc(&e)))).into_response(),
    }
}

async fn authorize_submit(State(s): State<AppState>, Form(f): Form<AuthorizeForm>) -> Response {
    let client = match check_request(&s, &f.q) {
        Ok(c) => c,
        Err(e) => {
            return (StatusCode::BAD_REQUEST, Html(format!("<p>{}</p>", esc(&e)))).into_response();
        }
    };
    // Slow down password guessing: a few tries a minute per user name.
    if s.limit
        .hit(&format!("login:{}", f.username.to_lowercase()))
        .is_err()
    {
        return page(
            &s,
            &f.q,
            &client,
            Some("Too many attempts. Wait a minute and try again."),
        )
        .into_response();
    }
    let user = match s.accounts.login(&f.username, &f.password) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return page(
                &s,
                &f.q,
                &client,
                Some("That user name and password don't match."),
            )
            .into_response();
        }
        Err(e) => return ApiError::internal(e).into_response(),
    };
    let scopes: BTreeSet<Scope> = [
        (f.read.is_some(), Scope::Read),
        (f.add.is_some(), Scope::Add),
        (f.edit.is_some(), Scope::Edit),
        (f.review.is_some(), Scope::Review),
    ]
    .into_iter()
    .filter_map(|(on, sc)| on.then_some(sc))
    .collect();
    if scopes.is_empty() {
        return page(&s, &f.q, &client, Some("Allow at least one thing.")).into_response();
    }
    let code = random();
    let mut codes = s.oauth.codes.lock().unwrap();
    codes.retain(|_, c| c.created.elapsed() < CODE_TTL);
    codes.insert(
        code.clone(),
        Code {
            client_id: f.q.client_id.clone(),
            redirect_uri: f.q.redirect_uri.clone(),
            challenge: f.q.code_challenge.clone(),
            user: user.id,
            scopes,
            client_name: client.name,
            created: Instant::now(),
        },
    );
    let sep = if f.q.redirect_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    let mut target = format!("{}{sep}code={code}", f.q.redirect_uri);
    if !f.q.state.is_empty() {
        target.push_str("&state=");
        target.push_str(&percent(&f.q.state));
    }
    Redirect::to(&target).into_response()
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    client_id: String,
    code_verifier: String,
}

fn grant_error(desc: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": "invalid_grant", "error_description": desc})),
    )
        .into_response()
}

async fn token(State(s): State<AppState>, Form(f): Form<TokenForm>) -> Response {
    if f.grant_type != "authorization_code" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "unsupported_grant_type"})),
        )
            .into_response();
    }
    let Some(code) = s.oauth.codes.lock().unwrap().remove(&f.code) else {
        return grant_error("unknown or used code");
    };
    if code.created.elapsed() > CODE_TTL {
        return grant_error("the code expired");
    }
    if code.client_id != f.client_id || code.redirect_uri != f.redirect_uri {
        return grant_error("the code was issued to another client or redirect URI");
    }
    if b64url(&Sha256::digest(f.code_verifier.as_bytes())) != code.challenge {
        return grant_error("PKCE verification failed");
    }
    let name = format!("{} (signed in)", code.client_name);
    match s
        .accounts
        .create_token(&code.user, &name, code.scopes.clone(), vec![])
    {
        Ok((_, secret)) => Json(json!({
            "access_token": secret,
            "token_type": "Bearer",
            "scope": code.scopes.iter().map(|s| scope_name(*s)).collect::<Vec<_>>().join(" "),
        }))
        .into_response(),
        Err(e) => ApiError::internal(e).into_response(),
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct LoginRequest {
    /// Leave out on a single-user server.
    #[serde(default)]
    username: String,
    password: String,
    /// A name for the token, e.g. "Laptop".
    name: Option<String>,
    /// read, add, edit, review (default: all four).
    scopes: Option<Vec<String>>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct LoginResponse {
    /// The API token; send it as `Authorization: Bearer <token>`.
    token: String,
    id: String,
    scopes: Vec<String>,
}

/// Sign in with a user name and password and get an API token, e.g. for the
/// desktop app connecting to this server.
#[utoipa::path(post, path = "/v1/auth/login", tag = "meta", request_body = LoginRequest,
    responses((status = 200, body = LoginResponse), (status = 401, body = crate::api::ErrorBody),
        (status = 429, body = crate::api::ErrorBody)))]
pub async fn login(
    State(s): State<AppState>,
    Json(r): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    if !s.accounts.can_login() {
        return Err(ApiError::forbidden(
            "sign-in is off on this server; set NEXTI_PASSWORD and restart it",
        ));
    }
    s.limit
        .hit(&format!("login:{}", r.username.to_lowercase()))
        .map_err(ApiError::rate_limited)?;
    let user = s
        .accounts
        .login(&r.username, &r.password)
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::unauthorized("that user name and password don't match"))?;
    let scopes: BTreeSet<Scope> = match r.scopes {
        Some(list) => list
            .iter()
            .map(|s| {
                Scope::parse(s).ok_or_else(|| ApiError::invalid(format!("unknown scope {s:?}")))
            })
            .collect::<Result<_, _>>()?,
        None => ALL_SCOPES.into_iter().collect(),
    };
    let name = r.name.unwrap_or_else(|| "signed in".into());
    let (info, secret) = s
        .accounts
        .create_token(&user.id, &name, scopes, vec![])
        .map_err(ApiError::internal)?;
    Ok(Json(LoginResponse {
        token: secret,
        id: info.id,
        scopes: info
            .scopes
            .iter()
            .map(|s| scope_name(*s).to_owned())
            .collect(),
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_server),
        )
        .route("/oauth/register", post(register))
        .route(
            "/oauth/authorize",
            get(authorize_page).post(authorize_submit),
        )
        .route("/oauth/token", post(token))
        .route("/v1/auth/login", post(login))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636() {
        // RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            b64url(&Sha256::digest(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn redirect_rules() {
        assert!(redirect_ok("https://claude.ai/api/mcp/auth_callback"));
        assert!(redirect_ok("http://localhost:33418/callback"));
        assert!(redirect_ok("http://127.0.0.1/cb"));
        assert!(!redirect_ok("http://evil.example/cb"));
        assert!(!redirect_ok("http://localhost.evil.example/cb"));
        assert!(!redirect_ok("javascript:alert(1)"));
    }
}
