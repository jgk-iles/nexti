# nexti-cli

The `nexti` command. It works on the same local collection as the desktop apps (`--collection PATH`, else `$NEXTI_COLLECTION`, else `~/.local/share/nexti/collection.nexti` on Linux).

```sh
cargo install --path crates/nexti-cli
nexti --help
```

Commands: `import`, `export`, `decks`, `search`, `stats`, `why`, `optimize`, `retention`, `history`, `undo`, `proposals`, `typing`, `token`, `sync`, and `mcp` (the local MCP server agents run). The hidden `acp-test-agent` is a scripted ACP agent for tests and demos. Examples are in the root README.
