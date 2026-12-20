# Zen Desktop

The AI coding agent that cannot bill you - structurally free-only. A Tauri 2 desktop app
built on the [Zen CLI](https://github.com/7enlabs/zencore) agent core via git dependencies.

## Architecture

- **`engine/`** - crate `zen_engine`: thin assembly layer over CLI crates (`zen-agent`,
  `zen-tools`, `zen-core` from `github.com/7enlabs/zencore` at pinned rev `40827a4`). Owns the
  Trust stack, the versioned event schema (`DesktopEvent`), and `run_task()` / `zen-desktop run`.
- **`desktop/`** - Tauri 2 app (Rust backend + web UI): session control room, model picker,
  onboarding, network log, scope/approval UI.
- **`core/`** - frozen pilot crate (`zen_core`); kept for reference, do not extend.
- **`rebuild/`** - cowsay pilot (byte-for-byte rebuild); kept for reference.

## Trust stack (merged on main)

| ID | Module | What it does |
|----|--------|--------------|
| R1 | `engine/src/cost_firewall.rs` | Structural zero-cost firewall: the engine can never call a paid model |
| R2 | `engine/src/timeline.rs` | Time-travel / undo-everything timeline model for the UI |
| R3 | `engine/src/scope.rs` | Ask-first + scope guard: agent declares files/dirs before acting |
| R4 | `engine/src/claims.rs` | Verified claims: agent assertions require evidence |
| R6 | `engine/src/convergence.rs` | Convergence guard: detects repair loops, forces re-plan |
| R12 | `engine/src/budget.rs` | Hard budget authority: per-task token/tool-call/duration budgets |

Also: R15 signed releases (`engine/src/release_signing.rs`, minisign verify), R5 sovereign
mode, R8 onboarding, R10 free-only router, R14 zero-telemetry.

## Build & test

```bash
cd engine && cargo test --locked                          # engine suite (285 test items at 09860af)
cd engine && cargo test --locked --features embedded      # embedded path (optional zencore deps)
cd engine && cargo clippy --all-targets -- -D warnings
cd engine && cargo fmt --check
```

GitHub Actions (`.github/workflows/`):
- `ci.yml` - `lint` and `test` for `rebuild`, `core` and `engine`: fmt, clippy `--locked
  --all-targets -D warnings`, `cargo test --release --locked`, on Ubuntu, macOS and Windows.
  The engine job also runs `--features embedded`.
- `secrets.yml` - gitleaks secret scanning on push, PR and weekly schedule.
- `release.yml` - builds Tauri installers (Linux/macOS/Windows) and updater artifacts on `v*` tags.
- `pr-agent-pilot.yml` - PR Agent free-model review (Route A, same config as CLI:
  `deepseek-v4.1-flash` with free fallbacks, auto-approval off) on PR opened, reopened,
  and ready for review.

`.gitlab-ci.yml` is a leftover from the GitLab mirror; GitHub Actions is the active CI.

## Roadmap

The authoritative roadmap is **Zen Desktop - Roadmap FINAL** (Notion, Zen Hub,
written by Z App, 2026-10-18). Milestones: v0.3.0 "Foundation + Trust" → v0.4.0
"Stream, Freedom & Hardening" → v0.5.0 "Control Room & Proof" → v1.0.0 "Stable & Open".

Legacy files kept for reference: `PLAN.md` (old), `RESEARCH.md`. `RELEASE-GATE-v0.3.0.md` is
the v0.3.0 gate report (run at commit 4249480; main has since advanced to `7aba733`).
The one blocker left before tagging is the Tauri signing secret pair
(`TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); the
checklist in `docs/release-checklist-v0.3.0.md` holds the rest.

Known version state at main `7aba733`: no `v0.3.0` tag yet; `engine` is `0.3.0`,
`desktop/src-tauri` is `0.3.0`, and both `Cargo.lock` files agree. CI on
`7aba733` is green (check-runs 23/23 success). The v0.3.0 eval passed 10/10 on
the release binary built from `20ffd139` (2026-12-19); changes since then are
docs, CI config and dependency updates. The tag cannot be signed until the
Tauri signing secrets are configured.

## Rules

- **Never push to `main`.** Work on a branch and open a pull request against `main`; one branch = one task = one PR (see `CONTRIBUTING.md`).
- **Free-only.** Only `:free`, engine-allowlisted, or local models in development and testing. Never spend money.
- **English** in repo (commits, docs, MRs); Vietnamese in reports/Notion.
- Release gate: before tagging, run context7 → ocr → e2e → rea → bughunter; tag only when all clean.

## Contributing

Zen Desktop is MIT-licensed open source and welcomes community
contributions. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to fork,
open a pull request, and sign off your commits (DCO, no CLA), and
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for the standards we hold each
other to.
