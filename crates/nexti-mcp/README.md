# nexti-mcp

Nexti's MCP server (`rmcp`): tools and read-only resources over the core operations, so Claude Code, Claude Desktop or any MCP client can browse the collection, add or edit notes, undo, and run a review session. Writes are proposals unless the user turned on Auto mode for that agent or token.

It is served three ways:

- `nexti mcp`: stdio, on the user's own collection (what ACP pairing uses too).
- `nexti mcp --http 127.0.0.1:7879`: Streamable HTTP on loopback, endpoint `/mcp`, no authentication.
- `nexti-server`'s `/mcp`: remote, with a token or OAuth sign-in; scopes and deck limits apply.

The tool list is in the root README. `cargo test -p nexti-mcp`.
