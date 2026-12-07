//! Two devices syncing through a real nexti-server over HTTP.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use nexti_core::ops::{ChangeSet, WriteMode};
use nexti_core::*;
use nexti_import::{ImportOptions, import_package};
use nexti_server::{Accounts, AppState, RateLimit, app};
use nexti_store::Collection;
use time::OffsetDateTime;

/// Start a multi-user server on a free port; returns its address.
fn start_server(dir: &Path) -> String {
    let accounts = Accounts::multi(dir).unwrap();
    accounts.add_user("joe", "correct horse").unwrap();
    let router = app(AppState::new(accounts, RateLimit::per_minute(10)));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, router).await.unwrap();
            });
    });
    format!("http://{addr}")
}

fn device(dir: &Path) -> Mutex<Collection> {
    Mutex::new(Collection::open(&dir.join("collection.nexti")).unwrap())
}

#[test]
fn sync_over_http() {
    let server_dir = tempfile::tempdir().unwrap();
    let url = start_server(server_dir.path());
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = device(da.path());
    let b = device(db.path());

    // Not connected yet.
    assert!(matches!(
        nexti_sync::sync(&a),
        Err(nexti_sync::SyncError::NotConnected)
    ));
    // Wrong password.
    let err = nexti_sync::connect(&a, &url, "joe", "nope", "Laptop").unwrap_err();
    assert!(err.to_string().contains("match"), "{err}");

    // A imports a deck with media, connects and uploads. The rate limit
    // (10 a minute) doesn't apply to sync calls.
    {
        let mut col = a.lock().unwrap();
        let apkg =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/public/sample-modern.apkg");
        let media = col.media_dir().to_owned();
        import_package(&apkg, col.store_mut(), &media, ImportOptions::default()).unwrap();
    }
    nexti_sync::connect(&a, &url, "joe", "correct horse", "Laptop").unwrap();
    let up = nexti_sync::sync(&a).unwrap();
    assert!(up.pushed > 10, "{up:?}");
    assert!(up.media_up > 0, "{up:?}");
    assert_eq!(
        up.pulled, 0,
        "our own rows coming back are not changes: {up:?}"
    );

    // B connects to the same account and gets everything, files included.
    // A trailing slash on the address is fine.
    nexti_sync::connect(&b, &format!("{url}/"), "joe", "correct horse", "Phone").unwrap();
    let down = nexti_sync::sync(&b).unwrap();
    assert!(down.pulled >= up.pushed, "{down:?}");
    assert_eq!(down.media_down, up.media_up, "{down:?}");
    {
        let (a, b) = (a.lock().unwrap(), b.lock().unwrap());
        assert_eq!(b.store().notes().unwrap(), a.store().notes().unwrap());
        assert_eq!(
            b.store().cards().unwrap().len(),
            a.store().cards().unwrap().len()
        );
        assert!(b.missing_media().unwrap().is_empty());
    }

    // An edit on B shows up on A.
    let note = {
        let mut col = b.lock().unwrap();
        let note = col.search_notes("deck:Japanese::Vocab", 1).unwrap()[0].clone();
        let field = note.fields.keys().next().unwrap().clone();
        let ops = col
            .update_note_ops(
                note.id,
                &BTreeMap::from([(field, "edited on B".into())]),
                None,
            )
            .unwrap();
        let cs = ChangeSet {
            id: ChangeId::new(),
            actor: Actor::User,
            ops,
            idempotency_key: None,
        };
        col.submit(cs, WriteMode::Apply, OffsetDateTime::now_utc())
            .unwrap();
        note
    };
    nexti_sync::sync(&b).unwrap();
    let r = nexti_sync::sync(&a).unwrap();
    assert!(r.pulled >= 1, "{r:?}");
    let seen = a.lock().unwrap().note(note.id).unwrap();
    assert!(seen.fields.values().any(|v| v == "edited on B"));

    // A quiet sync moves nothing up.
    let quiet = nexti_sync::sync(&a).unwrap();
    assert_eq!(quiet.pushed, 0, "{quiet:?}");
}
