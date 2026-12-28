# Pre-commit governance

## Document model

- `README.md` is the first-read router.
- `pre-commit.prd.md` owns the current ordinary-commit contract, safe legacy hook removal note, and explicit check/format guidance.
- PR、实际 CI 与评审记录（Issue 按需） preserve completed implementation history.

CI tier definitions and command coverage stay outside this topic, in
`doc/testing/ci/` and `scripts/ci-tests.sh`.

## Authority boundary

This router for `doc/scripts/precommit/` does not duplicate commands, failure procedures, or CI policy.

| Question | Canonical source |
| --- | --- |
| What runs before a local commit? | Nothing; see `pre-commit.prd.md` (new workspaces do not install a repo hook; the legacy pre-commit hook script was retired in `#7446`) |
| What should I run locally before batch-pushing or opening a PR? | `scripts/cargo-dev.sh` for package feedback plus `python3 scripts/check-local.py --profile quick` or `--profile affected`; see `testing-manual.md#local-check-entry` |
| How do I repair a formatting or explicit-validation failure? | `pre-commit.prd.md` plus explicit `env -u RUSTC_WRAPPER cargo fmt --all` / `scripts/check-local.py` (the legacy fix-precommit helper script was retired in `#7446`) |
| What does each CI tier cover? | `doc/testing/ci/ci-tiered-execution.prd.md` plus `scripts/ci-tests.sh` |
| What was completed for this topic? | PR、实际 CI 与评审记录（Issue 按需） |
| Where is scripts-module scope? | `doc/scripts/prd.md` |
| Where is current task status? | The actual PR/Task, CI and review records; see `doc/engineering/workflow/source-of-truth.md` |

## Maintenance

- Keep the two-file topic chain addressable in `doc/scripts/prd.index.md`.
- Update this router in the same change when a new pre-commit topic changes a first-read path or authority boundary.
- Completed project history stays in PRs, actual CI runs, and review records (Issues as needed); current behavior and operator actions stay in `pre-commit.prd.md`.
- Do not add redirect-only design or compatibility leaves. Historical review
  logs retain audit conclusions; exact deleted-path provenance stays in Git
  history.
