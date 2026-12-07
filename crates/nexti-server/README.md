# nexti-server

One binary that serves the REST API (`/v1`, spec at `/v1/openapi.json`), the remote MCP endpoint (`/mcp`) with OAuth sign-in for agents, password sign-in (`POST /v1/auth/login`), and sync.

```sh
cargo run --release -p nexti-server -- path/to/collection.nexti     # one collection; NEXTI_PASSWORD allows sign-in
NEXTI_PASSWORD='at least 8 chars' cargo run -p nexti-server -- --data ./srv user add joe
cargo run --release -p nexti-server -- --data ./srv                  # accounts, one collection each
cargo run -p nexti-server -- --openapi > docs/openapi.json          # refresh the committed spec
```

Settings: `--addr`/`NEXTI_ADDR` (default `127.0.0.1:7878`), `--data`/`NEXTI_DATA_DIR`, `NEXTI_RATE_LIMIT` (requests a minute per token, default 300), `NEXTI_PUBLIC_URL` (when behind a proxy). Health check: `GET /health`.

Docker, Compose with Caddy for HTTPS, systemd and backups: [docs/self-hosting.md](../../docs/self-hosting.md). `cargo test -p nexti-server`.
