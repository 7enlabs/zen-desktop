# v0.3.0 Release Checklist

Tag v0.3.0 per PLAN.md when: **g5 eval ≥5/10 passes + CI green on 3 OS**.

## 0. Current gate status (2026-12-27, main `de21b9f`)

Docs synced to main `de21b9f3fb3e1e49c9c28a117cfd67fa84b3fb0b`: CHANGELOG
and this checklist now record PR #91 (real app icons, merge `e2de37c`),
PR #94 (cleartext-logging fix, merge `de21b9f`, alerts 2, 3 and 4 fixed),
issue #93 closed in its original macOS rebuild scope, and issue #95 tracking
`test core (macos-latest)` cancelled on main `de21b9f` with an empty runner
and 0 steps (job 159499249473, run 51595437846).

Main `de21b9f` is not fully green: 18 success, 1 cancelled test core macOS,
0 failure out of 19 checks. Core macOS at `de21b9f` has not executed, and
release notes must not claim otherwise. Issue #95 closes only with an
official annotation for the cancelled job plus one fully green main run
after `de21b9f` with core macOS executed on a named runner with steps.

There is still no `v0.3.0` tag. Only the Tauri signing secret pair
(section 4) remains open before tagging: `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in GitHub Actions, matching the updater
pubkey already in `tauri.conf.json`. Do not generate a new keypair and do
not push the tag until both secrets are configured and a trial build and
signing run has verified the assets, updater signature and `latest.json`.

Previous status (2026-12-21, main `7aba733`):

Docs synced to main `7aba733a2ad07fcea33895089af146b693466bf4` on 2026-12-21:
CHANGELOG, README and this checklist now record the same state. CI on
`7aba733` is green (check-runs 23/23 success) and there is still no `v0.3.0`
tag. Merged since the eval binary at `20ffd139`: #77 eval record, #78 desktop
version 0.3.0, #80 PR Agent temperature fix, #82 README state, #83 tokio
1.54.2, #85 minisign-verify 0.3.2, #84 rust-ini 0.21.3 bump, #86 removal of
the unused `rust-ini` dependency and `tiny-keccak` lockfile prune. None of
these change engine behaviour, so the 10/10 eval result below stays the gate
evidence; no eval rerun was done for this docs sync.

Only the Tauri signing secret pair (section 4) remains open before tagging:
`TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in
GitHub Actions. Do not push the tag until both are configured.

Previous status (2026-12-19, main `20ffd139`):

Eval gate closed on 2026-12-19: Leader ran the release binary built from main
`20ffd139d807d4aebeda7ae035f6f10330d66315` (SHA256
`1d43f95ad5ebf539d991f8e57d9a09b6cff9139fc747bd44c52b900ee673f13f`) on
7en-server with zen CLI pin `40827a4` and model
`sand/deepseek/deepseek-v4.1-flash:free` via noibo: 10/10 tasks passed
(threshold 5/10), 25 turns, 191165 input tokens, 2452 output tokens, 0 429
errors. CHANGELOG has `## [0.3.0] - 2026-12-19` with the eval result. Merged
since `db2e3bf`: #69 gate sync, #72 and #74 model allowlists, #73 updater
pubkey fingerprints, #75 eval fail-fast.

Only the Tauri signing secret (section 4) remains open before tagging.

Previous status (2026-12-18, main `db2e3bf`):

Merged since the last checklist update:

- #62 `fix(desktop): align model guard with engine free policy` - desktop model
  guard honors the engine free-model allowlist, not only the `:free` suffix.
- #63 `chore(engine): bump zencore pin to 40827a4 and sync Cargo.lock` - the
  `zen-core` / `zen-agent` / `zen-tools` pin is `40827a4` in `engine/Cargo.toml`
  and both `Cargo.lock` files.
- #64 `ci: add cargo deny job (licenses, advisories, bans)` - supply-chain
  check runs in GitHub Actions CI on every PR.
- #65 `fix(engine): align check_free with engine free policy` - the CLI
  `run` / `eval` guard uses the same allowlist, so the default model
  `deepseek-v4.1-flash` is accepted.

Also merged: #66 docs gate sync, #67 pin comment, #68 version bump to
`0.3.0` with CHANGELOG entries (main `db2e3bf`).
CI on merge commit `db2e3bf` is green: check-runs 19/19 success (Analyze x4,
deny, desktop lock, lint x3, secrets, test core/engine/rebuild each on
macos/ubuntu/windows), 3 workflow runs on `db2e3bf` all success (ci
`50251281675`, CodeQL `50251280662`, Secrets `50251281727`).
Previously open before tagging: eval rerun on current main and CHANGELOG
`[0.3.0]` heading with the tag date and eval results; both are closed by the
2026-12-19 update above. Still open: the Tauri signing secret (section 4). The
Run PR Agent check can fail on the gateway key (`MODEL_API_KEY`) without any
diff error; that is an infrastructure blocker, not a code blocker.

Sections 1, 2 and 5 below are the October merge plan, kept for history; the
PR numbers there are long merged and no longer describe the open queue.

## 1. Pre-conditions - PRs that must merge first

| Roadmap step | PR | What it proves |
|---|---|---|
| g1 | (on main) | engine + fake-LLM tests, CI 3 OS |
| s1 | (on main, `eb5d364`) | event schema v1 + contract tests |
| g2 | #3 `lead/g2-smoke` | real `:free` run, 2 turns, $0.0 |
| g2+g5 | #4 `lead/claude-learnings` | `zen-desktop run`/`eval` binary, eval 10/10 pass |
| g4 | #6 `lead/g4-prompt-budget` | prompt ≤1200 tokens, fail-fast |
| g3 | #33 `lead/g3-rategate` | daily quota + model fallback |
| g3 infra | #8 `lead/p2-pretooluse-hook` | PreToolUse hook point |
| base | #1 `lead/rev-bump-04b742e` | CLI rev 04b742e + `Unknown` event arm |

Merge order: #1 → #3 → #4 → #6 → #8 → #33. Docs-only PRs (#2, #5, #7, #10–#22, #24, #25, #27–#29, #38) may merge any time; code PRs #23, #26, #30–#32, #34–#37, #39–#41 are v0.4.0/v0.5.0 scope and must NOT block v0.3.0.

Gate checks before tagging:
- [x] `zen-desktop eval` ≥5/10 pass on a real `:free` model: 10/10 on main 20ffd139 (2026-12-19, Leader run)
- [x] CI green on linux/windows/macos for the merge commit (db2e3bf: check-runs 19/19 success, ci run 50251281675; current main 7aba733: check-runs 23/23 success, 2026-12-21)
- [x] `cargo deny check` in CI (#64, licenses + advisories + bans)

## 2. Blockers to resolve

- [x] **Review queue from section 1** - those PRs are merged; current blockers
  are listed in section 0
- [ ] **atzenn/zencode#10** (RateGate placement) - #33 is engine-side; if CLI team claims it, drop #33 from the release
- [ ] **PR #4 CI fix** - commit `4715479` (`scrub_duration_ms`) must be pushed to `lead/claude-learnings` or the insta snapshot flakes on CI
- [x] **Supply-chain CI job** - merged as #64 `cargo deny` job in GitHub Actions

## 3. Release steps

1. Bump `engine/Cargo.toml`: `0.3.0-dev` → `0.3.0`. (`core` 0.1.0 and `rebuild` 0.2.0 keep their own versions.)
2. CHANGELOG entry under `## [0.3.0] - YYYY-MM-DD`: g2/g3/g4/g5 features, `:free`-only policy, eval results.
3. `git tag -a v0.3.0 -m "v0.3.0: agent engine on Zen CLI"` and push the tag - the existing `release.yml` builds binaries for linux-x86_64, macos-arm64, windows-x86_64.
4. GitHub Release notes template:
   > **v0.3.0** - `zen-desktop run` + `zen-desktop eval` on free-only models.
   > Includes: prompt budget (1200 tokens), RateGate daily quota, session persistence.
   > Requires no API keys for `:free` models. See `docs/troubleshooting.md`.

## 4. D3 requirement - updater keypair BEFORE v0.3.0

Per `docs/research/d3-plugins-updater-2026-10-17.md` (PR #18): `tauri-plugin-updater`
verifies artifacts against a public key baked into the binary. Shipping v0.3.0
without the real keypair strands every install on manual downloads forever.

- [ ] Zen runs `tauri signer generate -w` **once**, offline
- [ ] Private key → GitHub Actions secret `TAURI_SIGNING_PRIVATE_KEY` (never in git)
- [ ] Key password → GitHub Actions secret `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (never in git)
- [x] Public key in `tauri.conf.json` (`plugins.updater.pubkey`); minisign
  key ID `A459EE7B787B86FF`, sha256 of the base64 pubkey string
  `74f0198d65925d560abc1049a7e5478d9ac6f03271b7a4d3bc1bf30cb3d8e71d`,
  sha256 of the decoded pubkey bytes
  `a077e60ecb740ff9c618035c2b8b3b898980483c412191e9d42dddcdcf92ece0`
  (fingerprint in Notion still to record)

## 5. Post-release - v0.4.0 starts with

Already implemented (awaiting review, merge after the tag): #31 checkpoints,
#32 verify loop, #34 atomic writes, #36 plan mode, #39 compaction,
#40 parallel tools. Then: Tauri shell wiring (g6) per D1/D2 designs.
