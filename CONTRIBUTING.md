# Contributing to Zen Desktop

Thank you for your interest in contributing to Zen Desktop! Zen Desktop
is MIT-licensed open source. Contributions from the community are
welcome: bug reports, fixes, documentation, tests, and new ideas.

## Code of Conduct

This project follows the [Code of Conduct](CODE_OF_CONDUCT.md). By
participating, you agree to follow it.

## How to contribute

1. **Fork** this repository and clone your fork.
2. **Find something to work on.** Issues labelled
   [`good first issue`](https://github.com/7enlabs/zencode-desktop/labels/good%20first%20issue)
   are a good place to start. If you want to work on something bigger,
   open an issue first to discuss it.
3. **Create a branch** from the latest `main` in your fork.
4. **Make your change.** Keep the diff minimal and focused on one thing.
5. **Add or update tests** for behaviour changes. A bug fix must include
   a test that fails before the fix and passes after it.
6. **Sign off your commits** (Developer Certificate of Origin). Use
   `git commit -s` so each commit carries a `Signed-off-by` line. There
   is no CLA to sign.
7. **Push and open a pull request** against `main`. Write the PR in
   English (title, description, comments, commits).

## Pull request process

- **Never push directly to `main`.** All changes go through pull
  requests. One branch = one task = one PR.
- PRs must be in **English**.
- Link related issues. Keep the diff minimal — no unrelated refactors.
- A maintainer reviews every PR. Contributors do **not** self-merge.
- CI must be green. Run before pushing:

  ```bash
  cd engine && cargo fmt --check
  cd engine && cargo clippy --all-targets -- -D warnings
  cd engine && cargo test --locked
  ```

- Merge strategy: squash. Delete the branch after merge.

## Code standards

- Rust edition 2024. Follow `rustfmt` defaults.
- No `unwrap()` in production paths — use proper error types
  (`thiserror`/`anyhow`).
- No hardcoded secrets, API keys, or credentials. Ever.
- Cross-platform: code must work on Linux, macOS, and Windows.
  Use the `dirs` crate for paths, never hardcode `/home` or `C:\`.

## Clean-room rule

Zen Desktop is built clean-room. Never copy code, prompts, or tool
descriptions from other agent tools — even from memory of leaked
sources. Only public binaries, SDK types, official docs, and
changelogs may be used as references.

## Reporting security issues

See [SECURITY.md](SECURITY.md).
Do **not** open public issues for vulnerabilities.

## Questions

If you are unsure about something, open an issue and ask. Maintainers
answer in English on GitHub.
