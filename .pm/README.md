# Historical local PM materials (Retired)

The former local `.pm/` file-based task, role-memory, and registry runtime layer is retired.
Historical snapshots and archived task records remain permanently traceable in Git history (see pinned archive `4d8c742a9f5eca75c02a4156678d71ccc7e87d53`).

Ordinary development uses Git, PRs, actual CI results, and review records under the [development workflow](../doc/engineering/workflow/source-of-truth.md).
Do not commit runtime scratch, receipts, or role-memory YAML files under `.pm/` (enforced by `scripts/check-governance-hygiene.py`).
