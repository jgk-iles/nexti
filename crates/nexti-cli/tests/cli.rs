use std::path::Path;
use std::process::Command;

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/public")
        .join(name)
}

fn nexti() -> Command {
    Command::new(env!("CARGO_BIN_EXE_nexti"))
}

#[test]
fn import_prints_report_and_writes_collection() {
    let dir = tempfile::tempdir().unwrap();
    let collection = dir.path().join("collection.nexti");
    let out = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("import")
        .arg(fixture("sample-modern.apkg"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Imported: sample-modern.apkg"), "{text}");
    assert!(text.contains("filtered deck"), "{text}");
    assert!(collection.exists());
    assert!(dir.path().join("collection.nexti.media/neko.png").exists());

    let out = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("decks")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Physics"), "{text}");
    assert!(text.contains("  Vocab"), "{text}");
}

#[test]
fn dry_run_json() {
    let dir = tempfile::tempdir().unwrap();
    let collection = dir.path().join("c.nexti");
    let out = nexti()
        .env("NEXTI_COLLECTION", &collection)
        .args(["import", "--dry-run", "--json"])
        .arg(fixture("sample-legacy.apkg"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["format"], "anki21");
    assert_eq!(report["counts"]["notes"]["imported"], 8);
    assert!(!dir.path().join("c.nexti.media").exists());
}

#[test]
fn bad_file_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let bogus = dir.path().join("bogus.apkg");
    std::fs::write(&bogus, b"nope").unwrap();
    let out = nexti()
        .arg("--collection")
        .arg(dir.path().join("c.nexti"))
        .arg("import")
        .arg(&bogus)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("not a zip archive"), "{err}");
}
