#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
REPO="$TMP/repo"
mkdir -p "$REPO/scripts"
cp "$ROOT/scripts/"{new-task-worktree.sh,worktree-harness-lib.sh,find-python-with-module.sh} "$REPO/scripts/"
git -C "$REPO" init -q
git -C "$REPO" config user.email test@example.com
git -C "$REPO" config user.name test
printf 'tracked\n' >"$REPO/file"
git -C "$REPO" add .
git -C "$REPO" commit -qm initial
git -C "$REPO" branch -M main
git clone -q --bare "$REPO" "$TMP/origin.git"
git -C "$REPO" remote add origin "$TMP/origin.git"
git -C "$REPO" fetch -q origin
initial_head="$(git -C "$REPO" rev-parse HEAD)"
git clone -q "$TMP/origin.git" "$TMP/updater"
git -C "$TMP/updater" config user.email test@example.com
git -C "$TMP/updater" config user.name test
printf 'remote update\n' >"$TMP/updater/file"
git -C "$TMP/updater" commit -qam update
git -C "$TMP/updater" push -q origin main
latest_head="$(git -C "$TMP/updater" rev-parse HEAD)"
"$REPO/scripts/new-task-worktree.sh" docs isolated --path "$TMP/new" --init-docs --json >"$TMP/result"
test "$(git -C "$TMP/new" rev-parse HEAD)" = "$latest_head"
test "$(git -C "$REPO" rev-parse HEAD)" = "$initial_head"
"$REPO/scripts/new-task-worktree.sh" docs pinned --base "$initial_head" --path "$TMP/pinned" --json >/dev/null
test "$(git -C "$TMP/pinned" rev-parse HEAD)" = "$initial_head"
git -C "$REPO" remote set-url origin "$TMP/unavailable.git"
if "$REPO/scripts/new-task-worktree.sh" docs offline --path "$TMP/offline" --json >"$TMP/offline-result" 2>/dev/null; then
  echo 'failed fetch unexpectedly accepted' >&2; exit 1
fi
test ! -e "$TMP/offline"
if git -C "$REPO" show-ref --verify --quiet refs/heads/task/docs-offline; then exit 1; fi
python3 - "$TMP/offline-result" <<'CHECK'
import json,sys
result=json.load(open(sys.argv[1]))
assert result['failed_step']=='refresh_base' and not result['worktree_created']
CHECK
git -C "$REPO" branch codex/docs-attached "$initial_head"
"$REPO/scripts/new-task-worktree.sh" docs attached --branch codex/docs-attached --path "$TMP/attached" --json >/dev/null
test "$(git -C "$TMP/attached" rev-parse HEAD)" = "$initial_head"
test "$(git -C "$TMP/attached" branch --show-current)" = codex/docs-attached
# Old worktrees keep their identity on setup recovery without --branch.
"$REPO/scripts/new-task-worktree.sh" docs attached --path "$TMP/attached" --resume-setup --json >"$TMP/legacy-resume"
python3 - "$TMP/legacy-resume" <<'CHECK_LEGACY'
import json,sys
p=json.load(open(sys.argv[1]))
assert p['branch']=='codex/docs-attached'
assert p['mode']=='resume_setup'
CHECK_LEGACY
"$REPO/scripts/new-task-worktree.sh" docs isolated --path "$TMP/new" --resume-setup --json >/dev/null
test "$(git -C "$TMP/new" rev-parse HEAD)" = "$latest_head"
git -C "$REPO" remote set-url origin "$TMP/origin.git"
python3 - "$TMP/result" "$TMP/new" <<'CHECK'
import json,os,sys
p=json.load(open(sys.argv[1]))
assert p['branch']=='task/docs-isolated'
assert os.path.realpath(p['worktree_path'])==os.path.realpath(sys.argv[2])
assert 'pm_task' not in p
assert p['head'] and p['setup_status']=='complete'
assert set(p['doc_checks'])=={'prd'}
assert not os.path.lexists(sys.argv[2]+'/target')
CHECK
printf 'user work\n' >"$TMP/new/file"
if "$REPO/scripts/new-task-worktree.sh" docs isolated --path "$TMP/new" --json >/dev/null 2>&1; then
  echo 'duplicate path unexpectedly accepted' >&2; exit 1
fi
test "$(cat "$TMP/new/file")" = 'user work'
printf 'dirty\n' >"$REPO/file"
if "$REPO/scripts/new-task-worktree.sh" docs dirty --path "$TMP/dirty" >/dev/null 2>&1; then
  echo 'dirty source unexpectedly accepted' >&2; exit 1
fi
test ! -e "$TMP/dirty"
git -C "$REPO" checkout -- file
printf 'canonical config' >"$REPO/config.toml"
printf 'config.toml\n' >>"$REPO/.git/info/exclude"
mkdir -p "$REPO/.git/hooks"
cat >"$REPO/.git/hooks/post-checkout" <<'HOOK'
#!/usr/bin/env bash
printf 'hook user material' > hook-note
printf 'hook commit' > hook-commit
git add hook-commit
git commit -qm hook
HOOK
chmod +x "$REPO/.git/hooks/post-checkout"
# Fail config publication after Git registration; preserve hook/user material.
REAL_PYTHON="$(command -v python3)"
cat >"$REPO/scripts/find-python-with-module.sh" <<'FINDER'
#!/usr/bin/env bash
printf '%s\n' "$TEST_PYTHON"
FINDER
cat >"$TMP/failing-python" <<'PYTHON'
#!/usr/bin/env bash
case "$*" in *config.toml*) echo 'fixture config failure' >&2; exit 1;; esac
exec "$TEST_REAL_PYTHON" "$@"
PYTHON
chmod +x "$TMP/failing-python"
set +e
TEST_REAL_PYTHON="$REAL_PYTHON" TEST_PYTHON="$TMP/failing-python" "$REPO/scripts/new-task-worktree.sh" docs hook --path "$TMP/hook" --allow-dirty-source --json >"$TMP/failure"
code=$?
set -e
test "$code" = 1
python3 - "$TMP/failure" "$TMP/hook" <<'CHECK'
import json,subprocess,sys
from pathlib import Path
p=json.load(open(sys.argv[1]));w=Path(sys.argv[2])
assert p['worktree_created'] and p['setup_status']=='failed'
assert p['failed_step']=='config'
assert (w/'hook-note').read_text()=='hook user material'
assert subprocess.check_output(['git','-C',str(w),'log','-1','--format=%s'],text=True).strip()=='hook'
CHECK
cp "$ROOT/scripts/find-python-with-module.sh" "$REPO/scripts/"
head="$(git -C "$TMP/hook" rev-parse HEAD)"
printf 'user config' >"$TMP/hook/config.toml"
git -C "$REPO" config --local oasis7.task-worktree-family-name user-family
family_root="$(git -C "$REPO" config --local --get oasis7.task-worktrees-root)"
"$REPO/scripts/new-task-worktree.sh" docs hook --path "$TMP/hook" --resume-setup --worktrees-root "$TMP/alternate" --json >"$TMP/resumed"
test "$(git -C "$REPO" config --local --get oasis7.task-worktree-family-name)" = user-family
test "$(git -C "$REPO" config --local --get oasis7.task-worktrees-root)" = "$family_root"
"$REPO/scripts/new-task-worktree.sh" docs hook --path "$TMP/hook" --resume-setup --json >/dev/null
test "$(git -C "$TMP/hook" rev-parse HEAD)" = "$head"
test "$(cat "$TMP/hook/config.toml")" = 'user config'
test "$(cat "$TMP/hook/hook-note")" = 'hook user material'
mkdir "$TMP/hook/target"
printf 'keep' >"$TMP/hook/target/user"
"$REPO/scripts/new-task-worktree.sh" docs hook --path "$TMP/hook" --resume-setup --json >/dev/null
test "$(cat "$TMP/hook/target/user")" = keep
for extra in '--branch codex/wrong' '--with-harness'; do
  if "$REPO/scripts/new-task-worktree.sh" docs hook --path "$TMP/hook" --resume-setup $extra >/dev/null 2>&1; then exit 1; fi
done
help_out="$("$REPO/scripts/new-task-worktree.sh" --help)"
grep -Fq 'git worktree list --porcelain' <<<"$help_out"
mkdir -p "$TMP/updater/doc"
printf '# doc root\n' >"$TMP/updater/doc/README.md"
git -C "$TMP/updater" add doc/README.md
git -C "$TMP/updater" commit -qm 'add doc root'
git -C "$TMP/updater" push -q origin main
human_out="$("$REPO/scripts/new-task-worktree.sh" engineering batching --path "$TMP/human" --init-docs)"
grep -Fq "sed -n '1,160p' doc/README.md" <<<"$human_out"
grep -Fq 'check-local.py --profile quick|affected' <<<"$human_out"
if grep -Fq 'mkdir -p doc/engineering' <<<"$human_out" || grep -Fq '# create doc/engineering/prd.md' <<<"$human_out"; then
  echo 'human output must not suggest creating unindexed top-level module docs' >&2
  exit 1
fi
echo 'new-task-worktree.test: OK'
