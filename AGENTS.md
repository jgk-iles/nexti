# Working on Nexti (for agents and people)

- Read `docs/build-plan.md` first. Each GitHub issue maps to one item there.
- One core, many surfaces: put behaviour in `nexti-core` operations, then expose it through the desktop UI, REST and MCP. Never implement a feature in only one surface.
- Every write goes through a `ChangeSet` with an `Actor`. Agents and tokens propose by default (`ops::effective_mode`).
- Scheduling is FSRS only. Do not add heuristics that change intervals.
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` must pass before a PR.
- Never commit real user collections. Private test collections go in `fixtures/private/` (git-ignored).
- Keep PRs small and tied to one issue; reference it as `Closes #N`.
