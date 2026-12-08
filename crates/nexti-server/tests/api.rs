//! The REST API over an imported collection: tokens and scopes, deck
//! limits, proposals, review, rate limits and the OpenAPI document.

use std::collections::BTreeSet;
use std::path::Path;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use nexti_import::{ImportOptions, import_package};
use nexti_server::{AppState, RateLimit, app};
use nexti_store::{Collection, Scope, Store};
use serde_json::{Value, json};
use tower::ServiceExt;

struct Server {
    router: axum::Router,
    _media: tempfile::TempDir,
}

fn server(per_minute: u32) -> (Server, Collection) {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/public/sample-modern.apkg");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("c.nexti");
    let mut store = Store::open(&file).unwrap();
    import_package(&path, &mut store, dir.path(), ImportOptions::default()).unwrap();
    drop(store);
    // A second handle on the same file, for setting up tokens and checking.
    let admin = Collection::open(&file).unwrap();
    let state = AppState::open(&file, RateLimit::per_minute(per_minute)).unwrap();
    (
        Server {
            router: app(state),
            _media: dir,
        },
        admin,
    )
}

impl Server {
    async fn call(
        &self,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1 << 24).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

fn scopes(s: &[Scope]) -> BTreeSet<Scope> {
    s.iter().copied().collect()
}

#[tokio::test]
async fn tokens_scopes_and_proposals() {
    let (srv, mut admin) = server(1000);
    let (_, reader) = admin
        .create_token("reader", scopes(&[Scope::Read]), vec![])
        .unwrap();
    let (writer_info, writer) = admin
        .create_token(
            "writer",
            scopes(&[Scope::Read, Scope::Add, Scope::Edit]),
            vec![],
        )
        .unwrap();

    // No token, bad token.
    let (s, body) = srv.call("GET", "/v1/decks", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], "unauthorized");
    let (s, _) = srv.call("GET", "/v1/decks", Some("nxt_nope_x"), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Reads.
    let (s, decks) = srv.call("GET", "/v1/decks", Some(&reader), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        decks
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "Japanese::Vocab")
    );
    let (s, notes) = srv
        .call(
            "GET",
            "/v1/notes?q=deck:Japanese&limit=2",
            Some(&reader),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{notes}");
    assert_eq!(notes.as_array().unwrap().len(), 2);
    let (s, err) = srv
        .call("GET", "/v1/notes?q=%22unclosed", Some(&reader), None)
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{err}");

    // The reader cannot write.
    let add = json!({"notes": [{"deck": "Japanese::Vocab", "note_type": "Basic",
        "fields": {"Front": "犬", "Back": "dog"}, "tags": ["api"]}]});
    let (s, err) = srv
        .call("POST", "/v1/notes", Some(&reader), Some(add.clone()))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{err}");

    // The writer's add is a proposal, made as the token.
    let (s, out) = srv
        .call("POST", "/v1/notes", Some(&writer), Some(add.clone()))
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert_eq!(out["status"], "proposed");
    let change = out["change_id"].as_str().unwrap().to_owned();
    let (_, props) = srv.call("GET", "/v1/proposals", Some(&writer), None).await;
    assert_eq!(props[0]["id"], change.as_str());
    assert_eq!(props[0]["from"], format!("token {}", writer_info.id));
    // Other tokens don't see it.
    let (_, props) = srv.call("GET", "/v1/proposals", Some(&reader), None).await;
    assert!(props.as_array().unwrap().is_empty());

    // Dry run changes nothing; bad fields explain themselves.
    let mut dry = add.clone();
    dry["mode"] = json!("dry_run");
    let (_, out) = srv
        .call("POST", "/v1/notes", Some(&writer), Some(dry))
        .await;
    assert_eq!(out["status"], "dry_run");
    let bad = json!({"notes": [{"deck": "Nope", "note_type": "Basic", "fields": {}}]});
    let (s, err) = srv
        .call("POST", "/v1/notes", Some(&writer), Some(bad))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err["error"]["message"].as_str().unwrap().contains("Nope"),
        "{err}"
    );

    // Accept it, then it shows as applied.
    admin
        .accept(
            nexti_core::ChangeId(uuid::Uuid::parse_str(&change).unwrap()),
            time::OffsetDateTime::now_utc(),
        )
        .unwrap();
    let (_, st) = srv
        .call("GET", &format!("/v1/changes/{change}"), Some(&writer), None)
        .await;
    assert_eq!(st["status"], "applied");

    // With Auto mode the writer's edits apply at once.
    admin.set_auto_mode(&writer_info.actor(), true).unwrap();
    let (_, found) = srv
        .call("GET", "/v1/notes?q=tag:api", Some(&writer), None)
        .await;
    let id = found[0]["id"].as_str().unwrap().to_owned();
    let (s, out) = srv
        .call(
            "PATCH",
            &format!("/v1/notes/{id}"),
            Some(&writer),
            Some(json!({"fields": {"Back": "dog (inu)"}})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert_eq!(out["status"], "applied");
    let (_, note) = srv
        .call("GET", &format!("/v1/notes/{id}"), Some(&reader), None)
        .await;
    assert_eq!(note["fields"]["Back"], "dog (inu)");

    // History shows the token; undo by token works too.
    let (_, hist) = srv
        .call("GET", "/v1/history?limit=5", Some(&reader), None)
        .await;
    assert_eq!(hist[0]["actor"], format!("token {}", writer_info.id));
    let undo = json!({"change_ids": [hist[0]["id"]]});
    let (s, out) = srv
        .call("POST", "/v1/undo", Some(&writer), Some(undo))
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    let (_, note) = srv
        .call("GET", &format!("/v1/notes/{id}"), Some(&reader), None)
        .await;
    assert_eq!(note["fields"]["Back"], "dog");

    // Revoked tokens stop working.
    admin.revoke_token(&writer_info.id).unwrap();
    let (s, _) = srv.call("GET", "/v1/decks", Some(&writer), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn deck_limited_tokens_see_and_change_only_their_decks() {
    let (srv, mut admin) = server(1000);
    let (_, t) = admin
        .create_token(
            "japanese",
            scopes(&[Scope::Read, Scope::Add, Scope::Edit, Scope::Review]),
            vec!["Japanese".into()],
        )
        .unwrap();
    let (_, decks) = srv.call("GET", "/v1/decks", Some(&t), None).await;
    let names: Vec<_> = decks
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(!names.is_empty());
    assert!(names.iter().all(|n| n.starts_with("Japanese")), "{names:?}");

    let (_, notes) = srv
        .call("GET", "/v1/notes?limit=1000", Some(&t), None)
        .await;
    for n in notes.as_array().unwrap() {
        for d in n["decks"].as_array().unwrap() {
            assert!(d.as_str().unwrap().starts_with("Japanese"), "{n}");
        }
    }
    let add = json!({"notes": [{"deck": "Science::Physics", "note_type": "Basic",
        "fields": {"Front": "a", "Back": "b"}}]});
    let (s, err) = srv.call("POST", "/v1/notes", Some(&t), Some(add)).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{err}");
    let (s, _) = srv
        .call(
            "POST",
            "/v1/decks",
            Some(&t),
            Some(json!({"name": "Elsewhere"})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, out) = srv
        .call(
            "POST",
            "/v1/decks",
            Some(&t),
            Some(json!({"name": "Japanese::Kanji"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");

    // Review in its deck; FSRS schedules the answer.
    let (s, card) = srv
        .call("GET", "/v1/review/next?deck=Japanese", Some(&t), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{card}");
    assert_eq!(card["buttons"].as_array().unwrap().len(), 4);
    let (s, out) = srv
        .call(
            "POST",
            "/v1/review/answer",
            Some(&t),
            Some(json!({"card": card["id"], "rating": 3})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert!(out["due"].is_string());
    let (s, _) = srv
        .call("GET", "/v1/review/next?deck=Science", Some(&t), None)
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // The session summary counts that answer, and only in its own decks.
    let (s, sum) = srv
        .call(
            "GET",
            "/v1/review/summary?deck=Japanese&since=2000-01-01T00:00:00Z",
            Some(&t),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{sum}");
    assert_eq!(sum["reviews"], 1);
    assert_eq!(sum["week"].as_array().unwrap().len(), 7);
    let (s, _) = srv
        .call(
            "GET",
            "/v1/review/summary?deck=Science&since=2000-01-01T00:00:00Z",
            Some(&t),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn rate_limit_and_openapi() {
    let (srv, mut admin) = server(3);
    let (_, t) = admin
        .create_token("r", scopes(&[Scope::Read]), vec![])
        .unwrap();
    for _ in 0..3 {
        let (s, _) = srv.call("GET", "/v1/token", Some(&t), None).await;
        assert_eq!(s, StatusCode::OK);
    }
    let (s, err) = srv.call("GET", "/v1/token", Some(&t), None).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(err["error"]["code"], "rate_limited");

    let (s, spec) = srv.call("GET", "/v1/openapi.json", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(spec["openapi"].as_str().unwrap().starts_with("3."));
    for path in [
        "/v1/decks",
        "/v1/notes",
        "/v1/notes/{id}",
        "/v1/review/answer",
        "/v1/undo",
    ] {
        assert!(spec["paths"][path].is_object(), "missing {path}");
    }
    assert!(spec["components"]["securitySchemes"]["token"].is_object());
    let (s, _) = srv.call("GET", "/health", None, None).await;
    assert_eq!(s, StatusCode::OK);
}

/// docs/openapi.json is the published spec; regenerate it with
/// `cargo run -p nexti-server -- --openapi > docs/openapi.json`.
#[test]
fn published_spec_is_current() {
    use utoipa::OpenApi;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.json");
    let published: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let current = serde_json::to_value(nexti_server::ApiDoc::openapi()).unwrap();
    assert_eq!(
        published, current,
        "docs/openapi.json is stale; regenerate it"
    );
}

/// Remote MCP over Streamable HTTP: a token is required, its scopes and deck
/// limits apply, and its writes are proposals made as the token.
#[tokio::test]
async fn remote_mcp_with_a_token() {
    let (srv, mut admin) = server(1000);
    let (info, t) = admin
        .create_token(
            "agent",
            scopes(&[Scope::Read, Scope::Add, Scope::Review]),
            vec!["Japanese".into()],
        )
        .unwrap();

    async fn post(
        srv: &Server,
        token: Option<&str>,
        session: Option<&str>,
        body: Value,
    ) -> (StatusCode, Option<String>, Value) {
        let mut req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        let res = srv
            .router
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let session = res
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = to_bytes(res.into_body(), 1 << 24).await.unwrap();
        let text = String::from_utf8_lossy(&bytes).to_string();
        // JSON, or server-sent events with the response in a data line.
        let value = serde_json::from_str(&text).unwrap_or_else(|_| {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
                .find(|v| v.get("id").is_some())
                .unwrap_or(Value::Null)
        });

        (status, session, value)
    }

    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"remote-agent","version":"1"}}});
    let (s, _, _) = post(&srv, None, None, init.clone()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, session, out) = post(&srv, Some(&t), None, init).await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert!(
        out["result"]["capabilities"]["resources"].is_object(),
        "{out}"
    );
    let session = session.as_deref();
    post(
        &srv,
        Some(&t),
        session,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;

    let call = |id: u64, name: &str, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    let text = |v: &Value| {
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };

    let (_, _, out) = post(&srv, Some(&t), session, call(2, "list_decks", json!({}))).await;
    let decks: Value = serde_json::from_str(&text(&out)).unwrap();
    assert!(
        decks
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["name"].as_str().unwrap().starts_with("Japanese")),
        "{decks}"
    );

    // Outside its decks: refused. Inside: proposed, as the token.
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        call(
            3,
            "add_notes",
            json!({
        "deck": "Science::Physics", "note_type": "Basic",
        "notes": [{"fields": {"Front": "a", "Back": "b"}}]}),
        ),
    )
    .await;
    assert_eq!(out["result"]["isError"], true, "{out}");
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        call(
            4,
            "add_notes",
            json!({
        "deck": "Japanese::Vocab", "note_type": "Basic",
        "notes": [{"fields": {"Front": "猫", "Back": "cat"}}]}),
        ),
    )
    .await;
    let res: Value = serde_json::from_str(&text(&out)).unwrap();
    assert_eq!(res["status"], "proposed", "{out}");
    let p = admin.proposals().unwrap();
    assert_eq!(p[0].change.actor, info.actor());

    // No edit scope: undo is refused.
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        call(5, "undo_changes", json!({"change_ids": [res["change_id"]]})),
    )
    .await;
    assert_eq!(out["result"]["isError"], true, "{out}");

    // Review session.
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        call(6, "review_next", json!({"deck": "Japanese"})),
    )
    .await;
    let card: Value = serde_json::from_str(&text(&out)).unwrap();
    assert!(card["question"].is_string(), "{out}");
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        call(
            7,
            "review_answer",
            json!({"card_id": card["card_id"], "rating": 3}),
        ),
    )
    .await;
    let ans: Value = serde_json::from_str(&text(&out)).unwrap();
    assert!(ans["next_due"].is_string(), "{out}");

    // Resources.
    let (_, _, out) = post(
        &srv,
        Some(&t),
        session,
        json!({"jsonrpc":"2.0","id":8,"method":"resources/read","params":{"uri":"nexti://schema"}}),
    )
    .await;
    let schema: Value =
        serde_json::from_str(out["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        schema
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Basic")
    );
}

#[tokio::test]
async fn export_downloads() {
    let (srv, mut admin) = server(1000);
    let (_, all) = admin
        .create_token("all", scopes(&[Scope::Read]), vec![])
        .unwrap();
    let (_, jp) = admin
        .create_token("jp", scopes(&[Scope::Read]), vec!["Japanese".into()])
        .unwrap();
    let get = |uri: &str, t: &str| {
        Request::builder()
            .uri(uri.to_owned())
            .header("authorization", format!("Bearer {t}"))
            .body(Body::empty())
            .unwrap()
    };
    for uri in [
        "/v1/export",
        "/v1/export?format=full",
        "/v1/export?deck=Japanese&scheduling=false",
    ] {
        let res = srv.router.clone().oneshot(get(uri, &all)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{uri}");
        assert_eq!(res.headers()["content-type"], "application/zip");
        let bytes = to_bytes(res.into_body(), 1 << 26).await.unwrap();
        assert_eq!(&bytes[..2], b"PK", "{uri}");
    }
    // Deck-limited tokens: only their decks, never the full export.
    for (uri, want) in [
        ("/v1/export", StatusCode::FORBIDDEN),
        ("/v1/export?format=full", StatusCode::FORBIDDEN),
        ("/v1/export?deck=Science", StatusCode::FORBIDDEN),
        ("/v1/export?deck=Japanese", StatusCode::OK),
    ] {
        let res = srv.router.clone().oneshot(get(uri, &jp)).await.unwrap();
        assert_eq!(res.status(), want, "{uri}");
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    let enc = |s: &str| -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Accounts, then the OAuth flow a remote MCP client goes through: 401 with
/// metadata, registration, sign-in page, code, PKCE token swap. Each user
/// has their own collection.
#[tokio::test]
async fn accounts_and_oauth_sign_in() {
    use nexti_server::Accounts;
    let dir = tempfile::tempdir().unwrap();
    let accounts = Accounts::multi(dir.path()).unwrap();
    accounts.add_user("joe", "correct horse").unwrap();
    accounts.add_user("amy", "battery staple").unwrap();
    assert!(
        accounts.add_user("Joe", "another one").is_err(),
        "names are unique"
    );
    let router = app(AppState::new(accounts, RateLimit::per_minute(1000)));
    let send = |req: Request<Body>| {
        let router = router.clone();
        async move {
            let res = router.oneshot(req).await.unwrap();
            let status = res.status();
            let headers = res.headers().clone();
            let bytes = to_bytes(res.into_body(), 1 << 24).await.unwrap();
            (status, headers, String::from_utf8_lossy(&bytes).to_string())
        }
    };

    // An agent without a token is pointed at the metadata.
    let (s, h, _) = send(
        Request::post("/mcp")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let www = h["www-authenticate"].to_str().unwrap();
    assert!(
        www.contains("resource_metadata=\"http://localhost/.well-known/oauth-protected-resource\""),
        "{www}"
    );
    let (_, _, meta) = send(
        Request::get("/.well-known/oauth-protected-resource")
            .header("host", "localhost")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let meta: Value = serde_json::from_str(&meta).unwrap();
    assert_eq!(meta["authorization_servers"][0], "http://localhost");
    let (_, _, asm) = send(
        Request::get("/.well-known/oauth-authorization-server")
            .header("host", "localhost")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let asm: Value = serde_json::from_str(&asm).unwrap();
    assert_eq!(asm["code_challenge_methods_supported"][0], "S256");

    // Register.
    let (s, _, reg) = send(
        Request::post("/oauth/register")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"redirect_uris": ["http://localhost:9999/cb"], "client_name": "Test agent"})
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{reg}");
    let client_id = serde_json::from_str::<Value>(&reg).unwrap()["client_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (s, _, _) = send(
        Request::post("/oauth/register")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"redirect_uris": ["http://evil.example/cb"]}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // RFC 7636 test vector.
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let params = [
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", "http://localhost:9999/cb"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", "xyz 1"),
        ("scope", "read add"),
    ];
    let (s, _, html) = send(
        Request::get(format!("/oauth/authorize?{}", form(&params)))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(html.contains("Connect Test agent to Nexti"), "{html}");
    assert!(html.contains(r#"name="username""#));

    let mut wrong = params.to_vec();
    wrong.extend([("username", "joe"), ("password", "nope"), ("read", "1")]);
    let post = |body: String| {
        Request::post("/oauth/authorize")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let (s, _, html) = send(post(form(&wrong))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(html.contains("don&#39;t match"), "{html}");

    let mut right = params.to_vec();
    right.extend([
        ("username", "joe"),
        ("password", "correct horse"),
        ("read", "1"),
        ("add", "1"),
    ]);
    let (s, h, _) = send(post(form(&right))).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    let location = h["location"].to_str().unwrap().to_owned();
    assert!(
        location.starts_with("http://localhost:9999/cb?code="),
        "{location}"
    );
    assert!(location.ends_with("&state=xyz%201"), "{location}");
    let code = location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();

    let token_req = |verifier: &str| {
        Request::post("/oauth/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(form(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", "http://localhost:9999/cb"),
                ("client_id", &client_id),
                ("code_verifier", verifier),
            ])))
            .unwrap()
    };
    let (s, _, out) = send(token_req("wrong-verifier-wrong-verifier-wrong-verifier")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{out}");
    // A failed swap uses the code up.
    let (s, _, _) = send(token_req(verifier)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Again, properly this time.
    let (_, h, _) = send(post(form(&right))).await;
    let location = h["location"].to_str().unwrap().to_owned();
    let code2 = location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();
    let (s, _, out) = send(
        Request::post("/oauth/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(form(&[
                ("grant_type", "authorization_code"),
                ("code", &code2),
                ("redirect_uri", "http://localhost:9999/cb"),
                ("client_id", &client_id),
                ("code_verifier", verifier),
            ])))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["token_type"], "Bearer");
    assert_eq!(out["scope"], "read add");
    let joe = out["access_token"].as_str().unwrap().to_owned();

    // Joe's token works in Joe's (empty) collection and writes as a proposal.
    let bearer = |t: &str, req: axum::http::request::Builder| {
        req.header("authorization", format!("Bearer {t}"))
    };
    let (s, _, out) = send(
        bearer(&joe, Request::post("/v1/decks"))
            .header("content-type", "application/json")
            .body(Body::from(json!({"name": "French"}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["status"],
        "proposed"
    );

    // Amy signs in with the API and sees nothing of Joe's.
    let (s, _, out) = send(
        Request::post("/v1/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"username": "amy", "password": "battery staple", "name": "Laptop"})
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    let amy = serde_json::from_str::<Value>(&out).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, _, props) = send(
        bearer(&amy, Request::get("/v1/proposals"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(props, "[]");
    let (_, _, props) = send(
        bearer(&joe, Request::get("/v1/proposals"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(props.contains("French"), "{props}");
    let (s, _, _) = send(
        Request::post("/v1/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"username": "amy", "password": "wrong"}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(dir.path().join("users").read_dir().unwrap().count() == 2);
}

#[tokio::test]
async fn edit_a_note_type() {
    let (srv, mut admin) = server(1000);
    let (_, reader) = admin
        .create_token("reader", scopes(&[Scope::Read]), vec![])
        .unwrap();
    let (_, editor) = admin
        .create_token("editor", scopes(&[Scope::Read, Scope::Edit]), vec![])
        .unwrap();
    let (s, nt) = srv
        .call("GET", "/v1/note-types/Basic", Some(&reader), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{nt}");
    assert_eq!(nt["fields"][1]["name"], "Back");
    assert!(nt["notes"].as_u64().unwrap() > 0);
    assert!(nt["templates"][0]["cards"].as_u64().unwrap() > 0);

    let change = json!({"fields": [{"name": "Front"}, {"name": "Meaning", "from": "Back"}]});
    let (s, cards) = srv
        .call(
            "POST",
            "/v1/note-types/Basic/preview",
            Some(&reader),
            Some(change.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{cards}");
    assert!(!cards[0]["question"].as_str().unwrap().is_empty());

    let (s, _) = srv
        .call(
            "PATCH",
            "/v1/note-types/Basic",
            Some(&reader),
            Some(change.clone()),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, out) = srv
        .call("PATCH", "/v1/note-types/Basic", Some(&editor), Some(change))
        .await;
    assert_eq!(s, StatusCode::OK, "{out}");
    assert_eq!(out["status"], "proposed");
    assert!(
        out["summary"][0]
            .as_str()
            .unwrap()
            .contains("rename 1 field")
    );
    // Not applied until the user accepts.
    assert_eq!(admin.note_type("Basic").unwrap().fields[1].name, "Back");

    let (s, err) = srv
        .call(
            "PATCH",
            "/v1/note-types/Basic",
            Some(&editor),
            Some(json!({"fields": []})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("at least one field")
    );
}
