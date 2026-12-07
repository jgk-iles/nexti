# nexti-acp

Pairing with the user's own agent over the [Agent Client Protocol](https://agentclientprotocol.com). Nexti is the ACP client: it launches the agent (Claude through `npx -y @agentclientprotocol/claude-agent-acp`, the Gemini CLI, or any ACP command) as a subprocess and hands it `nexti mcp` as its tools, so its writes arrive as proposals. Replies, tool calls and permission requests come back as `Event`s for the UI.

Newline-delimited JSON-RPC over stdio on plain threads (no async runtime), with types from `agent-client-protocol-schema`. `registry.rs` reads the public ACP Registry so the app can offer more agents.

```sh
cargo test -p nexti-acp
# pair from the terminal; the scripted agent needs no account
NEXTI_ACP_AGENT="nexti acp-test-agent" cargo run -p nexti-acp --example pair -- <collection> "make 3 cards about Rust"
```

`NEXTI_ACP_AGENT="command args"` picks the agent. The `nexti` binary must be on `PATH` or next to the app.
