# Changelog
All notable changes follow [Keep a Changelog](https://keepachangelog.com/) and [SemVer](https://semver.org/).

## [Unreleased]

## [0.3.0] - 2026-12-19

### Verified (main 20ffd139)
- engine: independent `zen-desktop eval` on the release binary built from main `20ffd139d807d4aebeda7ae035f6f10330d66315` passed 10/10 tasks (create-file, create-nested, read-then-edit, overwrite, two-files, fix-typo, append-line, bash-rename, read-report, mkdir-and-write): 25 turns, 191165 input tokens, 2452 output tokens, 0 429 errors, using `zen` CLI pin `40827a4` and model `sand/deepseek/deepseek-v4.1-flash:free` via noibo. Threshold is >=5/10. Binary SHA256 `1d43f95ad5ebf539d991f8e57d9a09b6cff9139fc747bd44c52b900ee673f13f`.
- release: eval gate closed; the remaining pre-tag blocker is the Tauri signing secret (`TAURI_SIGNING_PRIVATE_KEY`), then tag `v0.3.0`.

### Changed (2026-12-24 to 2026-12-25, main de21b9f; v0.3.0 not tagged yet, Tauri signing secrets pending)
- desktop: real app icons for issue #90 (#91, merge e2de37c). Rebuild, engine and core macOS jobs all succeeded on named runners in the rerun of main e2de37c (run 51562620125, attempt 2).
- security: stop logging sensitive values in clear text (#94, merge de21b9f); CodeQL reported no new alerts on the PR and cleartext-logging alerts 2, 3 and 4 are fixed on main.
- ci: issue #93 is closed in its original scope, the macOS rebuild job, with success evidence on main e2de37c and main de21b9f. Issue #95 separately tracks `test core (macos-latest)` on main de21b9f, cancelled with an empty runner and 0 steps (job 159499249473, run 51595437846).
- release: main de21b9f is not fully green: 18 success, 1 cancelled test core macOS, 0 failure out of 19 checks. Core macOS at de21b9f has not executed. No `v0.3.0` tag yet; the Tauri signing secret pair in GitHub Actions remains the pre-tag blocker, and the private key must match the updater pubkey already in `tauri.conf.json` - do not generate a new keypair.

### Changed (2026-12-21, main 7aba733; v0.3.0 not tagged yet, Tauri signing secrets pending)
- docs: CHANGELOG, README and the v0.3.0 release checklist synced to main `7aba733`; the eval record above stays on the binary built from `20ffd139`, because the changes since then are docs, CI config and dependency updates, not engine behaviour.
- deps: tokio 1.54.1 -> 1.54.2 (#83) and minisign-verify 0.3.1 -> 0.3.2 (#85) in `engine`; unused `rust-ini` removed from `desktop/src-tauri` and `tiny-keccak` pruned from its lockfile (#86, after the short-lived rust-ini 0.21.3 bump in #84).
- ci: PR Agent drops `temperature` for the `gpt-6-luna:free` reasoning fallback (#80).
- docs: v0.3.0 eval 10/10 result and release gate recorded (#77); desktop version bumped to 0.3.0 to match the tag and updater (#78); README recorded the v0.3.0 state at `a9fd3e8` (#82).
- release: CI on main `7aba733` is green (check-runs 23/23 success); no `v0.3.0` tag yet. The only pre-tag blocker left is the Tauri signing secret pair (`TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) in GitHub Actions.

### Changed (2026-12-18, main 20ffd139; v0.3.0 not tagged yet, Tauri signing secret pending)
- engine: cost firewall allowlist adds bee-tok/bee-tok/deepseek-v4.1-flash-1214 (#72) and five KiraAI free models (#74).
- engine: eval fails fast when the zen CLI binary is missing, bypasses permissions, and surfaces per-task errors (#75).
- docs: record updater pubkey fingerprints in signed-releases (#73).
- engine: version bumped `0.3.0-dev` -> `0.3.0` for the v0.3.0 tag; `desktop/src-tauri` bumped 0.1.0 -> 0.3.0 to match the v0.3.0 tag and updater bundle version; `core` 0.1.0 and `rebuild` 0.2.0 keep their own versions.
- engine: zencore pin bumped to `40827a4` and both `Cargo.lock` files synced (#63); pin comment synced (#67).
- desktop/engine: model guard and CLI `check_free` aligned with the engine free-model allowlist, so allowlisted models without the `:free` suffix are accepted (#62, #65).
- CI: `cargo deny` job added (licenses, advisories, bans) (#64); PR Agent gained a second free fallback model (#58).
- release: updater `latest.json` generation and minisign-signed `SHA256SUMS` (#56); macOS updater archive named with the version token (#57).
- docs: v0.3.0 release gate status synced to current main (#66).
- engine: zencore pin bumped from `d9d5c22` to `195fa19` (#50) and `desktop/src-tauri/Cargo.lock` synced to it (#51); Cargo.lock repaired and tauri bumped to 2.13.1 (#49).
- rename: ZenCode -> Zen (Zen Desktop, Zen CLI) across repo, packages and binary (#16, #18, #21); model providers hidden, model + base URL only (#24, #25); clean-room competitor brand names removed from prose and UI (#20).
- engine: task run path moved to CLI subprocess `zen -p --output-format stream-json` (DV-3, #14); stream-json v1 parser + fixtures (#3); contract harness DV-4 (#7); stdio NDJSON bridge PoC (#17); embedded zencore path behind `embedded` feature (#29); fake zen scripts written atomically to avoid ETXTBSY (#15).
- security: rustls-webpki / webpki-roots bumps (#8); closed 5 of 6 issue #43 alerts (zip, cookie, insecure randomness) (#45); gitleaks secret scanning workflow (#12, fixture allowlist #13). Remaining glib 0.18.5 alert tracked in #44.
- desktop: design-audit fixes plus Vietnamese font bundling (#9); G3-G11 gaps closed (#10); native save for network log export scoped to `$DOWNLOAD` (G5, #11).
- CI/docs: PR Agent free-model review (#1, #4, #23); release workflow builds real Tauri installers (#22); Dependabot for cargo (#31, #32); `docs/approvals.yml` approval policy as code in observe mode (#26); contribution policy community-facing MIT open source (#28); security policy and contributing guide added.
- deps: Dependabot bumps for tokio, sha2, anyhow, uuid, minisign-verify, serde_json, serde, tauri-build, tauri plugins and cookie (#33-#42, #46-#48).

### Changed (2026-10-18, ZD Leader review batch 5; review: docs/reviews/2026-10-18-lead-branches.md)
- build: ZenCode CLI crates bumped from rev `04b742e` to `250e8d4` (CLI security fixes) in `engine/` and `desktop/src-tauri/`.
- engine/desktop: the Tauri app and the `zencode` binary declare the working directory as the R3 scope instead of setting `dangerous_allow_all`; `zencode` canonicalizes `--cwd` so relative paths stay in scope.
- engine: `ipc_bridge::BridgeSink::to_ndjson` returns `anyhow::Result<String>` instead of panicking.
- docs: release gate renumbered to `RELEASE-GATE-v0.3.0.md` (v0.3.0 "Foundation + Trust"; the v0.4.0 file is removed); README rewritten for the Desktop app; `docs/engine-api.md` updated for GitLab and the R3 scope; `PLAN.md` marked superseded by the final roadmap.

### Added (2026-10-18, ZD Leader review batch 4; review: docs/reviews/2026-10-18-lead-branches.md)
- engine: `smart_router` (R10) - pure free-only model router with fallback chain and health tracking; BYOK only as explicit opt-in.
- engine: `telemetry` (R14) - zero-telemetry guard and auditable network log (`RunOptions.telemetry_log`); desktop Network tab (`desktop/src/network.js`).
- engine: `sovereign` (R5) - loopback-only inference policy, preflight and hash-chained attestation log; `desktop/src/sovereign.js`; adds `sha2`.
- engine: `config_import` - one-click import of external agent configs.
- desktop: R8 60-second onboarding (`desktop/src/onboarding.js`, 19 node tests).
- docs: `RELEASE-GATE-v0.4.0.md`; CLI hand-off list of parked agent-core branches in `docs/upstream-proposals.md`.

### Changed (2026-10-18, OCR review M1–M3 via `lead/ocr-fixes`)
- engine: **tool calls are denied by default**; set `RunOptions::dangerous_allow_all` (or declare an R3 scope) to run tools. The `zencode` binary, the g2 smoke example and the Tauri app opt in explicitly.
- engine: `base_url` / `model` are validated (non-empty, http(s) scheme) before the cost firewall runs.
- engine: `RecordingSink::to_ndjson` returns `anyhow::Result<String>` instead of panicking.

### Added (2026-10-18, R15 signed releases - ZD Leader `lead/signed-releases-r15`; review: docs/reviews/2026-10-18-r15-signed-releases.md)
- release: minisign-signed releases - `tools/sign-release.sh`, `tools/verify-release.sh`, `docs/signed-releases.md`, engine `release_signing` (offline verification via `minisign-verify`, trusted-comment binding, updater key validation); release public key `docs/keys/zencode-release.pub` (key id `A459EE7B787B86FF`) wired into the Tauri updater; GitLab release endpoint added.

### Changed (2026-10-18, ZD Leader branch review: docs/reviews/2026-10-18-lead-branches.md)
- build: `zen-core`/`zen-agent`/`zen-tools` are fetched from the GitLab mirror `https://gitlab.com/atzenn/zencode.git` (rev `04b742e`); the desktop crate's `zen-core` is aligned from `3a09220` to `04b742e` so only one copy is built.

### Added (ZD Leader branches merged 2026-10-18)
- docs: `docs/e2e/` sanitized E2E transcripts, updated `docs/engine-api.md`, `docs/README.md` index.
- docs: research D1–D11, P5 task schema, ACP research, upstream proposals, troubleshooting, release checklist, platform matrix, dependency audit; `deny.toml`; g2 smoke example; CLI rev bump to `04b742e`.

### Added (ZD Leader MRs !1–!6, merged 2026-10-18; review: docs/reviews/2026-10-18-lead-mrs.md)
- engine: `cost_firewall` (R1) - rejects non-`:free`, non-allowlisted models before any network call; `SpendMeter`.
- engine: `claims` (R4) - Verified Claims registry, `ClaimingSink`, `run_task_with_claims`; `DesktopEvent::SessionEnd` with claim counts.
- engine: `convergence` (R6) - loop detection and forced re-plan guard (not yet wired into runs).
- engine: `budget` (R12) - opt-in per-task hard budget (`RunOptions.budget`); adds `async-trait`.
- engine: `scope` (R3) - opt-in declared-scope guard (`RunOptions.scope`) + `desktop/src/scope.js` approval card.
- desktop: R2 time-travel timeline - `checkpoints`, `session_store`, `ipc_bridge`, `timeline` modules and the Tauri 2 shell (`desktop/src-tauri`, `desktop/src`).

### Fixed
- engine: budget checker now wraps the scope guard instead of being shadowed by it; `SessionEnd` handled in IPC; CI-safe `Instant` in a budget test; checkpoint shadow repo keeps CRLF bytes (`core.autocrlf=false`).

### Added
- engine: `events` - versioned (v1) UI event schema, `RecordingSink`, `run_task_with_sink`, NDJSON parser rejecting unknown versions; insta contract snapshot.

### Added
- `engine/` (zencode_engine): `run_task()` runs the ZenCode CLI agent loop (zen-agent @3a09220) with Read/Edit/Write/Bash; 4 integration tests against a fake OpenAI-compatible server on localhost (g1).

### Added
- core: `JsonlLog` (append-only JSONL, tolerates a truncated last line, trims a corrupt tail) and `dedupe_instructions` (AGENTS.md/CLAUDE.md with identical content are injected only once).
- New std-only crate `core/` (`zencode_core` 0.1.0): agent seams `Llm`, `Tool`, `Sandbox` (fail-closed `NoSandbox`, honest `Isolation`), `SessionLog` (append-only `MemoryLog` with `replay_context` and `fork`) and a minimal loop `run_turn`; invariant "everything the model sees is logged". 6 integration tests.
- CI lint and test jobs now run a crate matrix (`rebuild`, `core`).
- `PLAN.md` roadmap for the agent core.
- `--cow-color aurora`: diagonal hue gradient, 24-bit when `COLORTERM=truecolor|24bit`, else xterm 256-colour.
- `--cow-color <red|green|yellow|blue|magenta|cyan|white|gray|bold|rainbow>` and `--color=auto|always|never` (ZenCode extension). Default `auto`: colour only on a terminal, honours `NO_COLOR` and `CLICOLOR_FORCE`; piped output stays byte-identical to cowsay@1.6.0. Windows enables VT processing via `SetConsoleMode` (std-only FFI).
- Commit `Cargo.lock`; CI builds/tests with `--locked`.
- New CI lint job: `cargo fmt --check` + `cargo clippy -D warnings` for Linux, Windows and macOS targets.
- Code formatted with rustfmt; clippy fixes (`is_some_and` / `is_none_or`).

## [0.2.0] - 2026-10-16
### Added
- `-W auto` now falls back to the real terminal width (Unix `ioctl(TIOCGWINSZ)`, Windows `GetConsoleScreenBufferInfo`), std-only FFI.
- Release workflow: tag `v*` → test + build binaries for Linux x86_64, macOS arm64, Windows x86_64 → GitHub Release.

## [0.1.0] - 2026-10-16
### Added
- Std-only Rust rebuild of npm `cowsay@1.6.0` (byte-for-byte default output, 21/21 golden cases).
- Library API `cowsay_bubble::say(text, &Options)`, `Wrap::{None, Hard, Words}`, `auto_width()`.
- CLI: `-W N|auto`, `-n`, `--word-wrap`, 190 embedded cowfiles, `-f`, `-r`, `-l`, modes `-bdgpstwy`, `-e`, `-T`, `--think`/`cowthink`.
- CI matrix Ubuntu/macOS/Windows.
