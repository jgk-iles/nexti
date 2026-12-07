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

/// An agent works on the note the user is writing: it reads the editor's
/// draft over MCP and suggests an edit, which waits on the draft for the
/// user instead of changing it.
#[test]
fn mcp_agent_suggests_edits_to_the_note_in_the_editor() {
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
    {
        let mut col = nexti_store::Collection::open(&collection).unwrap();
        let mut d = col
            .open_draft(Some("Basic"), Some("Science::Physics"))
            .unwrap();
        d.fields.insert("Front".into(), "Unit of force?".into());
        col.save_draft(d).unwrap();
    }

    let mut child = nexti()
        .arg("--collection")
        .arg(&collection)
        .args(["mcp", "--agent", "Claude", "--via", "acp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |id: u32, method: &str, params: serde_json::Value| {
        let msg = serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap()
    };
    call(
        1,
        "initialize",
        serde_json::json!({"protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"t","version":"1"}}),
    );
    let tool = |res: serde_json::Value| -> serde_json::Value {
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap_or(serde_json::Value::String(text.into()))
    };
    let note = tool(call(
        2,
        "tools/call",
        serde_json::json!({"name":"get_editor_note","arguments":{}}),
    ));
    assert_eq!(note["open"], true, "{note}");
    assert_eq!(note["deck"], "Science::Physics");
    assert_eq!(note["fields"][0]["value"], "Unit of force?");

    let out = tool(call(
        3,
        "tools/call",
        serde_json::json!({"name":"suggest_editor_edit","arguments":{
            "fields":{"Back":"The newton (N)"},"tags":["physics"],"reason":"Filled the back"}}),
    ));
    assert_eq!(out["status"], "suggested", "{out}");
    let bad = call(
        4,
        "tools/call",
        serde_json::json!({"name":"suggest_editor_edit","arguments":{"fields":{"Nope":"x"}}}),
    );
    assert_eq!(bad["result"]["isError"], true, "{bad}");
    child.kill().ok();
    child.wait().ok();

    let col = nexti_store::Collection::open(&collection).unwrap();
    assert_eq!(col.draft().unwrap().unwrap().fields["Back"], "");
    let s = col.draft_suggestions().unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].fields["Back"], "The newton (N)");
    assert_eq!(s[0].comment, "Filled the back");
    assert!(matches!(&s[0].actor, nexti_core::Actor::Agent { name, .. } if name == "Claude"));
}

/// Pairing from the Add screen: the message carries a note that the user is
/// writing a note, and the agent suggests edits to that draft over MCP. The
/// suggestion waits on the draft; nothing is proposed or added.
#[test]
fn acp_pairing_agent_suggests_edits_to_the_draft() {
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
    {
        let mut col = nexti_store::Collection::open(&collection).unwrap();
        let mut d = col.open_draft(Some("Basic"), None).unwrap();
        d.fields
            .insert("Front".into(), "Powerhouse of the cell?".into());
        col.save_draft(d).unwrap();
    }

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
    assert!(matches!(next(), Event::Ready { .. }));

    pairing.prompt_with_context(
        "Fill in the rest",
        Some("[Nexti: the user is writing a note in the Add screen.]"),
    );
    let mut text = String::new();
    loop {
        match next() {
            Event::Text(t) => text.push_str(&t),
            Event::Permission(req) => pairing.answer_permission(req.id, Some("allow")),
            Event::TurnEnded(_) => break,
            _ => {}
        }
    }
    // Nexti's tool preamble, the screen context, then the user's words.
    assert!(text.contains("context blocks: 2"), "{text}");
    assert!(text.contains("\"status\": \"suggested\""), "{text}");
    drop(pairing);

    let col = nexti_store::Collection::open(&collection).unwrap();
    let s = col.draft_suggestions().unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].fields["Back"], "Back from the test agent");
    assert_eq!(col.draft().unwrap().unwrap().fields["Back"], "");
    assert_eq!(col.proposal_count().unwrap(), 0);
}
