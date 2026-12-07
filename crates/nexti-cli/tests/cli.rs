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

/// An MCP client (spoken as raw JSON-RPC over stdio, as Claude does) adds a
/// note; it waits as a proposal until `nexti proposals accept`.
#[test]
fn mcp_agent_proposes_and_user_accepts() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = tempfile::tempdir().unwrap();
    let collection = dir.path().join("collection.nexti");
    let ok = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("import")
        .arg(fixture("sample-modern.apkg"))
        .output()
        .unwrap();
    assert!(ok.status.success());

    let mut child = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut send = |v: serde_json::Value| {
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    };
    let mut recv = || {
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap()
    };
    send(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"claude-code","title":"Claude Code","version":"1"}}}),
    );
    let init = recv();
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("proposal")
    );
    send(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    send(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tools = recv();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for t in [
        "list_decks",
        "list_note_types",
        "search_notes",
        "add_notes",
        "preview_card",
        "history",
        "undo_changes",
        "review_next",
        "review_reveal",
        "review_answer",
        "mark_typed_answer",
    ] {
        assert!(names.contains(&t), "{names:?}");
    }
    // Read-only resources.
    send(serde_json::json!({"jsonrpc":"2.0","id":20,"method":"resources/list"}));
    let res = recv();
    let uris: Vec<&str> = res["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert!(
        uris.contains(&"nexti://schema") && uris.contains(&"nexti://stats"),
        "{uris:?}"
    );
    send(
        serde_json::json!({"jsonrpc":"2.0","id":21,"method":"resources/read","params":{"uri":"nexti://search-syntax"}}),
    );
    let res = recv();
    assert!(
        res["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("deck:"),
        "{res}"
    );
    // A review session as the agent: question, then back, then a rating.
    send(
        serde_json::json!({"jsonrpc":"2.0","id":22,"method":"tools/call","params":{
        "name":"review_next","arguments":{"deck":"Japanese"}}}),
    );
    let res = recv();
    let card: serde_json::Value =
        serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(card["question"].is_string(), "{res}");
    assert!(
        card.get("answer").is_none(),
        "the back stays hidden until review_reveal"
    );
    send(
        serde_json::json!({"jsonrpc":"2.0","id":23,"method":"tools/call","params":{
        "name":"review_reveal","arguments":{"card_id":card["card_id"]}}}),
    );
    let res = recv();
    assert!(
        res["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("answer"),
        "{res}"
    );
    send(
        serde_json::json!({"jsonrpc":"2.0","id":24,"method":"tools/call","params":{
        "name":"review_answer","arguments":{"card_id":card["card_id"],"rating":3}}}),
    );
    let res = recv();
    assert_ne!(res["result"]["isError"], true, "{res}");
    send(
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
        "name":"add_notes","arguments":{"deck":"Science::Physics","note_type":"Basic",
        "notes":[{"fields":{"Front":"Unit of force?","Back":"Newton"},"tags":["physics"]}]}}}),
    );
    let res = recv();
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    let body: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(body["status"], "proposed", "{text}");

    // A bad call comes back as a tool error the agent can read.
    send(
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
        "name":"add_notes","arguments":{"deck":"Science::Physics","note_type":"Nope",
        "notes":[{"fields":{"Front":"x"}}]}}}),
    );
    let res = recv();
    assert_eq!(res["result"]["isError"], true, "{res}");
    drop(send);
    child.kill().ok();
    child.wait().ok();

    let run = |args: &[&str]| {
        let out = nexti()
            .arg("--collection")
            .arg(&collection)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let list = run(&["proposals"]);
    assert!(list.contains("from Claude Code"), "{list}");
    assert!(list.contains("Unit of force?"), "{list}");
    assert!(run(&["proposals", "accept", "all"]).contains("Accepted 1"));
    assert!(run(&["proposals"]).contains("No proposals waiting"));
}

/// ACP pairing end to end: Nexti (the client) launches an agent, hands it
/// `nexti mcp` as a tool server, the agent asks permission, then proposes a
/// card through the MCP server. The proposal is recorded as coming from the
/// agent over ACP.
#[test]
fn acp_pairing_agent_proposes_through_nexti_tools() {
    use nexti_acp::{AgentSpec, Event, NextiTools, Pairing};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let collection = dir.path().join("collection.nexti");
    let ok = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("import")
        .arg(fixture("sample-modern.apkg"))
        .output()
        .unwrap();
    assert!(ok.status.success());

    let bin = env!("CARGO_BIN_EXE_nexti");
    let spec = AgentSpec {
        name: "Test agent".into(),
        command: bin.into(),
        args: vec!["acp-test-agent".into()],
        env: vec![],
    };
    let tools = NextiTools {
        command: bin.into(),
        collection: collection.clone(),
    };
    let (pairing, rx) = Pairing::start(&spec, dir.path(), Some(&tools)).unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(30)).expect("event");
    assert_eq!(
        next(),
        Event::Ready {
            agent: "Test agent".into()
        }
    );

    pairing.prompt("Make a card about mitochondria");
    let mut text = String::new();
    let mut tool_states = Vec::new();
    loop {
        match next() {
            Event::Text(t) => text.push_str(&t),
            Event::Tool { status, title, .. } => {
                assert_eq!(title, "Propose a card");
                tool_states.push(status);
            }
            Event::Permission(req) => {
                assert_eq!(req.title, "Propose a card");
                let allow = req.choices.iter().find(|c| c.kind == "allow_once").unwrap();
                pairing.answer_permission(req.id, Some(&allow.option_id));
            }
            Event::TurnEnded(reason) => {
                assert_eq!(reason, "end_turn");
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(
        text.contains("You said: Make a card about mitochondria"),
        "{text}"
    );
    // The first message carries Nexti's context ahead of the user's words.
    assert!(text.contains("context blocks: 1"), "{text}");
    assert!(text.contains("\"nexti\""), "{text}");
    assert!(text.contains("\"status\": \"proposed\""), "{text}");
    assert_eq!(tool_states, ["pending", "completed"]);

    // Rejecting permission makes the tool fail and proposes nothing.
    pairing.prompt("Another card please");
    loop {
        match next() {
            Event::Permission(req) => pairing.answer_permission(req.id, Some("reject")),
            Event::Tool { status, .. } if status != "pending" => assert_eq!(status, "failed"),
            Event::TurnEnded(_) => break,
            _ => {}
        }
    }
    drop(pairing);

    let out = nexti()
        .arg("--collection")
        .arg(&collection)
        .arg("proposals")
        .output()
        .unwrap();
    let list = String::from_utf8(out.stdout).unwrap();
    assert!(list.contains("from Test agent"), "{list}");
    assert_eq!(list.matches("Add to").count(), 1, "{list}");
}
