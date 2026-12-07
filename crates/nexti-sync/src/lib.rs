//! Sync client: sign in to a Nexti server, then push and pull (see
//! `nexti_store::sync` for how rows merge).
//!
//! The collection is locked only while rows are read or written, not while
//! waiting on the network, so the app stays usable during a long upload.

use std::ops::DerefMut;
use std::sync::Mutex;
use std::time::Duration;

use nexti_store::{Collection, PullPage, PushOutcome, SyncRow, safe_media_name};
use serde::{Deserialize, Serialize};

/// Rows sent per push request.
const PUSH_CHUNK: usize = 1000;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("this collection is not connected to a server")]
    NotConnected,
    #[error("{0}")]
    Server(String),
    #[error("could not reach the server: {0}")]
    Network(String),
    #[error(transparent)]
    Store(#[from] nexti_store::StoreError),
}

pub type Result<T> = std::result::Result<T, SyncError>;

/// What a sync did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub pushed: usize,
    /// Rows that changed here (rows already the same are not counted).
    pub pulled: usize,
    /// Pushed rows where the server had a newer edit.
    pub kept_server: usize,
    pub media_up: usize,
    pub media_down: usize,
}

struct Client {
    agent: ureq::Agent,
    base: String,
    token: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn base_url(server: &str) -> String {
    server.trim().trim_end_matches('/').to_owned()
}

#[derive(Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Deserialize)]
struct ErrorDetail {
    message: String,
}

fn net(e: ureq::Error) -> SyncError {
    SyncError::Network(e.to_string())
}

/// Turn a non-2xx response into the server's message.
fn check(mut res: ureq::http::Response<ureq::Body>) -> Result<ureq::http::Response<ureq::Body>> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    let message = res
        .body_mut()
        .read_json::<ErrorBody>()
        .map(|b| b.error.message)
        .unwrap_or_else(|_| status.to_string());
    Err(SyncError::Server(message))
}

impl Client {
    fn new(server: &str, token: &str) -> Self {
        Self {
            agent: agent(),
            base: base_url(server),
            token: token.to_owned(),
        }
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    fn push(&self, rows: &[SyncRow]) -> Result<PushOutcome> {
        #[derive(Serialize)]
        struct Body<'a> {
            rows: &'a [SyncRow],
        }
        let res = self
            .agent
            .post(format!("{}/v1/sync/push", self.base))
            .header("authorization", self.auth())
            .send_json(Body { rows })
            .map_err(net)?;
        check(res)?
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_json()
            .map_err(net)
    }

    fn pull(&self, cursor: i64) -> Result<PullPage> {
        let res = self
            .agent
            .get(format!("{}/v1/sync/pull", self.base))
            .query("cursor", cursor.to_string())
            .header("authorization", self.auth())
            .call()
            .map_err(net)?;
        check(res)?
            .body_mut()
            .with_config()
            .limit(512 * 1024 * 1024)
            .read_json()
            .map_err(net)
    }

    fn put_media(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let res = self
            .agent
            .put(format!("{}/v1/sync/media/{}", self.base, encode(name)))
            .header("authorization", self.auth())
            .header("content-type", "application/octet-stream")
            .send(bytes)
            .map_err(net)?;
        check(res).map(|_| ())
    }

    fn get_media(&self, name: &str) -> Result<Vec<u8>> {
        let res = self
            .agent
            .get(format!("{}/v1/sync/media/{}", self.base, encode(name)))
            .header("authorization", self.auth())
            .call()
            .map_err(net)?;
        check(res)?
            .body_mut()
            .with_config()
            .limit(512 * 1024 * 1024)
            .read_to_vec()
            .map_err(net)
    }
}

/// Percent-encode a path segment.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Serialize)]
struct LoginRequest<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    username: &'a str,
    password: &'a str,
    name: &'a str,
}

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
}

/// Sign in with a password and get a full-access token for this device.
/// Leave `username` empty on a single-user server.
pub fn login(server: &str, username: &str, password: &str, device: &str) -> Result<String> {
    let res = agent()
        .post(format!("{}/v1/auth/login", base_url(server)))
        .send_json(LoginRequest {
            username,
            password,
            name: device,
        })
        .map_err(net)?;
    let out: LoginResponse = check(res)?.body_mut().read_json().map_err(net)?;
    Ok(out.token)
}

/// Sign in and connect the collection to the server. The next [`sync`]
/// uploads it (or merges it with what the server already has).
pub fn connect(
    col: &Mutex<Collection>,
    server: &str,
    username: &str,
    password: &str,
    device: &str,
) -> Result<()> {
    let token = login(server, username, password, device)?;
    col.lock()
        .unwrap()
        .sync_connect(&base_url(server), &token)?;
    Ok(())
}

/// Push local changes, then pull the server's, then move media files.
pub fn sync(col: &Mutex<Collection>) -> Result<SyncReport> {
    sync_with(|| col.lock().unwrap())
}

/// [`sync`] for apps that keep the collection inside their own state:
/// `lock` is called around each piece of database work.
pub fn sync_with<G: DerefMut<Target = Collection>>(lock: impl Fn() -> G) -> Result<SyncReport> {
    let (target, pending, media_dir) = {
        let c = lock();
        let target = c.sync_target()?.ok_or(SyncError::NotConnected)?;
        (target, c.sync_pending()?, c.media_dir().to_owned())
    };
    let client = Client::new(&target.server, &target.token);
    let mut report = SyncReport::default();
    let mut missing_on_server = Vec::new();
    for chunk in pending.chunks(PUSH_CHUNK) {
        let out = client.push(chunk)?;
        lock().sync_mark_pushed(chunk)?;
        report.pushed += chunk.len();
        report.kept_server += out.kept_server;
        missing_on_server = out.missing_media;
    }

    let mut cursor = target.cursor;
    let mut rows = Vec::new();
    loop {
        let page = client.pull(cursor)?;
        cursor = page.cursor;
        rows.extend(page.rows);
        if !page.more {
            break;
        }
    }
    report.pulled = lock().sync_apply_pull(rows, cursor)?;

    // Files the server lacks and we have go up; files we lack come down.
    for name in missing_on_server {
        if let Ok(bytes) = std::fs::read(media_dir.join(&name)) {
            client.put_media(&name, &bytes)?;
            report.media_up += 1;
        }
    }
    let missing_here = lock().missing_media()?;
    for name in missing_here {
        if !safe_media_name(&name) {
            continue;
        }
        match client.get_media(&name) {
            Ok(bytes) => {
                lock().put_synced_media(&name, &bytes)?;
                report.media_down += 1;
            }
            // The server may not have it either yet; try next time.
            Err(SyncError::Server(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(report)
}
