# nexti-sync

Sync client: signs in to a `nexti-server`, then pushes local changes and pulls the server's (media included). How rows merge is in `nexti_store::sync`: the later edit wins, notes are merged field by field, and the losing edit stays in history. The collection is only locked while rows are read or written, not while waiting on the network.

Used by `nexti sync` and the desktop apps' Sync screen:

```sh
nexti sync connect https://your-server --user joe   # password from NEXTI_PASSWORD or stdin
nexti sync                                          # sync now
nexti sync status
```

`cargo test -p nexti-sync`
