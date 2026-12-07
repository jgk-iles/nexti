//! `nexti acp-test-agent`: a scripted ACP agent, for tests and for trying the
//! pairing panel without an AI account. Use it in the app with
//! `NEXTI_ACP_AGENT="nexti acp-test-agent"`.
//!
//! On each prompt it echoes the message, then asks permission to use a
//! tool. If allowed and the message mentions "card", it starts the MCP
//! server the client handed it (Nexti's own) and proposes a Basic note whose
//! front is the message, exactly as a real agent would.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn send(v: Value) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{v}").unwrap();
    out.flush().unwrap();
}

fn update(session: &str, update: Value) {
    send(json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": session, "update": update}}));
}

fn say(session: &str, text: &str) {
    update(
        session,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
    );
}

/// Call one MCP tool on a stdio server; returns the text result.
fn mcp_call(server: &Value, tool: &str, args: Value) -> Result<String, String> {
    let command = server["command"].as_str().ok_or("no command")?;
    let argv: Vec<String> = server["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut child = Command::new(command)
        .args(&argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut rpc = |v: Value, wait: bool| -> Value {
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
        if !wait {
            return Value::Null;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_default()
    };
    rpc(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},
        "clientInfo":{"name":"test-agent","version":"1"}}}),
        true,
    );
    rpc(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        false,
    );
    let res = rpc(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name": tool, "arguments": args}}),
        true,
    );
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let text = res["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    if res["result"]["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

pub fn run() {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut mcp_servers: Vec<Value> = Vec::new();
    let mut next_id = 1000;
    while let Some(Ok(line)) = lines.next() {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = msg["id"].clone();
        match msg["method"].as_str() {
            Some("initialize") => send(json!({"jsonrpc":"2.0","id":id,"result":{
                "protocolVersion": 1,
                "agentCapabilities": {},
                "agentInfo": {"name": "nexti-acp-test-agent", "version": "0"},
                "authMethods": []}})),
            Some("session/new") => {
                mcp_servers = msg["params"]["mcpServers"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                send(json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"test-session"}}));
            }
            Some("session/prompt") => {
                let session = msg["params"]["sessionId"].as_str().unwrap_or("").to_owned();
                // The last block is the user's own words (earlier ones are context).
                let text = msg["params"]["prompt"]
                    .as_array()
                    .and_then(|b| b.last())
                    .and_then(|b| b["text"].as_str())
                    .unwrap_or("")
                    .to_owned();
                let blocks = msg["params"]["prompt"].as_array().map_or(0, Vec::len);
                let tools: Vec<&str> = mcp_servers
                    .iter()
                    .filter_map(|s| s["name"].as_str())
                    .collect();
                say(&session, &format!("You said: {text}. "));
                say(
                    &session,
                    &format!("(context blocks: {}, tools: {tools:?})", blocks - 1),
                );
                update(
                    &session,
                    json!({"sessionUpdate":"tool_call","toolCallId":"t1",
                    "title":"Propose a card","kind":"edit","status":"pending"}),
                );
                next_id += 1;
                send(
                    json!({"jsonrpc":"2.0","id":next_id,"method":"session/request_permission",
                    "params":{"sessionId":session,
                        "toolCall":{"toolCallId":"t1","title":"Propose a card"},
                        "options":[
                            {"optionId":"allow","name":"Allow","kind":"allow_once"},
                            {"optionId":"always","name":"Always allow","kind":"allow_always"},
                            {"optionId":"reject","name":"Reject","kind":"reject_once"}]}}),
                );
                // Wait for the answer (ignore anything else meanwhile).
                let mut allowed = false;
                for line in lines.by_ref() {
                    let Ok(line) = line else { break };
                    let Ok(m) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if m["id"] == json!(next_id) {
                        let chosen = &m["result"]["outcome"]["optionId"];
                        allowed = chosen == "allow" || chosen == "always";
                        break;
                    }
                }
                let mut status = if allowed { "completed" } else { "failed" };
                let in_editor = msg["params"]["prompt"].as_array().is_some_and(|b| {
                    b.iter()
                        .rev()
                        .skip(1)
                        .any(|b| b["text"].as_str().is_some_and(|t| t.contains("Add screen")))
                });
                if allowed && in_editor {
                    // Fill the empty fields of the note being written.
                    let result = mcp_servers
                        .first()
                        .ok_or("no MCP server".to_owned())
                        .and_then(|s| {
                            let note = mcp_call(s, "get_editor_note", json!({}))?;
                            let note: Value =
                                serde_json::from_str(&note).map_err(|e| e.to_string())?;
                            let fields: serde_json::Map<String, Value> = note["fields"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|f| f["value"] == "")
                                .filter_map(|f| f["name"].as_str())
                                .map(|n| (n.to_owned(), json!(format!("{n} from the test agent"))))
                                .collect();
                            mcp_call(
                                s,
                                "suggest_editor_edit",
                                json!({"fields": fields, "tags": ["test-agent"],
                                    "reason": "Filled the empty fields"}),
                            )
                        });
                    match result {
                        Ok(r) => say(&session, &format!(" Suggested: {r}")),
                        Err(e) => {
                            status = "failed";
                            say(&session, &format!(" Could not suggest: {e}"));
                        }
                    }
                } else if allowed && text.contains("card") {
                    let result = mcp_servers
                        .first()
                        .ok_or("no MCP server".to_owned())
                        .and_then(|s| {
                            let decks = mcp_call(s, "list_decks", json!({}))?;
                            let decks: Value =
                                serde_json::from_str(&decks).map_err(|e| e.to_string())?;
                            let deck = decks[0]["name"].as_str().ok_or("no decks")?.to_owned();
                            mcp_call(
                                s,
                                "add_notes",
                                json!({"deck": deck, "note_type": "Basic",
                            "notes": [{"fields": {"Front": text, "Back": "from the test agent"}}]}),
                            )
                        });
                    match result {
                        Ok(r) => say(&session, &format!(" Proposed: {r}")),
                        Err(e) => {
                            status = "failed";
                            say(&session, &format!(" Could not propose: {e}"));
                        }
                    }
                }
                update(
                    &session,
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status": status}),
                );
                send(json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
            }
            Some(_) if !id.is_null() => send(json!({"jsonrpc":"2.0","id":id,
                "error":{"code":-32601,"message":"not supported"}})),
            _ => {}
        }
    }
}
