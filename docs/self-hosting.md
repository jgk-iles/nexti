# Self-hosting Nexti

The Nexti server is one program, `nexti-server`. It serves the REST API, the remote MCP endpoint for agents, sign-in, and sync for the desktop app. It stores one SQLite file per person, plus their media files. It needs no database server, no Redis, and nothing else.

Everything works self-hosted, for free.

## Quick start with Docker

```sh
git clone https://github.com/jgk-iles/nexti && cd nexti
docker build -t nexti-server .
docker run -d --name nexti -p 7878:7878 -v nexti-data:/data nexti-server
docker exec -it nexti nexti-server user add joe     # asks for a password
```

The server is now on port 7878. Put HTTPS in front of it before you use it over the internet (see below).

## With HTTPS (Docker Compose and Caddy)

`compose.yaml` runs the server behind [Caddy](https://caddyserver.com), which fetches and renews a certificate automatically.

1. Point a domain (say `nexti.example.com`) at the machine, with ports 80 and 443 open.
2. Put the domain in the two marked places in `compose.yaml`.
3. Run:

```sh
docker compose up -d
docker compose exec nexti nexti-server user add joe
```

## Without Docker

Build the binary (`cargo build --release -p nexti-server`), or download it from a release. Then:

```sh
# Several people: an accounts list and one collection each, under --data.
NEXTI_PASSWORD='a long password' nexti-server --data /srv/nexti user add joe
nexti-server --data /srv/nexti --addr 0.0.0.0:7878

# Just you: serve one collection file; NEXTI_PASSWORD is its sign-in password.
NEXTI_PASSWORD='a long password' nexti-server ~/nexti/collection.nexti
```

A systemd unit:

```ini
[Unit]
Description=Nexti server
After=network-online.target

[Service]
ExecStart=/usr/local/bin/nexti-server --data /srv/nexti
Environment=NEXTI_ADDR=127.0.0.1:7878
Environment=NEXTI_PUBLIC_URL=https://nexti.example.com
User=nexti
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

## Settings

| Variable | Default | What it does |
|---|---|---|
| `NEXTI_DATA_DIR` (`--data`) | `/data` in Docker | Folder for accounts and everyone's collections |
| `NEXTI_ADDR` (`--addr`) | `127.0.0.1:7878`, or `0.0.0.0:7878` in Docker | Where to listen |
| `NEXTI_PUBLIC_URL` | none | The address people and agents use, such as `https://nexti.example.com`. Set it whenever the server sits behind a proxy or a domain: sign-in links and agent sign-in use it |
| `NEXTI_PUBLIC_HOST` | none | Extra host names the MCP endpoint accepts (comma-separated). It already accepts `localhost` and the host in `NEXTI_PUBLIC_URL` |
| `NEXTI_RATE_LIMIT` | `300` | API requests a minute per token. Sync is not counted |
| `NEXTI_PASSWORD` | none | The password for a single-collection server. With `user add`, the new user's password |
| `RUST_LOG` | none | Logging, such as `info` |

## Connecting

- **Desktop app**: open **Sync**, then enter the server's address and your user name and password. The first sync uploads your collection. After that, the app syncs on start and every few minutes.
- **Command line**: `nexti sync connect https://nexti.example.com --user joe`, then `nexti sync`.
- **Agents (MCP)**: add `https://nexti.example.com/mcp` as a remote MCP server in Claude or any client that supports MCP sign-in. A Nexti sign-in page opens, where you choose what the agent may do. Clients without sign-in can use an API token instead (`Authorization: Bearer …`). Create one in the app under API tokens, or with `nexti token create`.
- **REST**: see `/v1/openapi.json` on your server, or `docs/openapi.json`.

## Users

```sh
nexti-server --data /srv/nexti user add amy    # Docker: docker exec -it nexti nexti-server user add amy
nexti-server --data /srv/nexti user list
```

Each user's collection is `users/<id>/collection.nexti` in the data folder, with media in `collection.nexti.media/` next to it.

## Backups

Everything lives in the data folder. Back it up while the server is stopped, or use SQLite's online backup on each `collection.nexti` (`sqlite3 collection.nexti ".backup backup.nexti"`). Anyone can also download a full export of their own collection from the app or the API (`GET /v1/export?format=full`): JSON, a SQLite copy and the media.

## Updating

Pull and rebuild (`git pull && docker compose up -d --build`), or replace the binary and restart. Collections are not migrated yet. Until the first release, a new version may refuse older collection files: export first.
