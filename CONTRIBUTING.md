# Contributing to Nexti

Thanks for helping. Nexti is licensed under [AGPL-3.0-or-later](LICENSE), and contributions come in under the same license.

## Sign off your commits (DCO)

Nexti uses the [Developer Certificate of Origin](https://developercertificate.org/) (DCO), not a contributor licence agreement. By signing off a commit you certify that you wrote it, or otherwise have the right to submit it under the project's license.

Add a sign-off line to every commit:

```
Signed-off-by: Your Name <you@example.com>
```

`git commit -s` adds it for you, using your `user.name` and `user.email`. To sign off commits you already made on a branch, run `git rebase --signoff main`.

## Before you open a pull request

See [AGENTS.md](AGENTS.md) for conventions, which apply to people and agents alike. In short:

- Read `docs/build-plan.md`; each issue maps to one item there.
- Keep PRs small and tied to one issue (`Closes #N`).
- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` must pass.
- Never commit real user collections.
