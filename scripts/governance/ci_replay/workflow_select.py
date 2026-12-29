"""Shared zero-trust `select` planning and scheduling projection for `rust.yml` and `rust-full.yml` (#8240).

Security boundary:
- Workflow `select` jobs extract `scripts/governance` from `policy_sha` (trusted baseline commit,
  never the untrusted PR candidate worktree) into `$RUNNER_TEMP/ci-authority/rust-plan` before
  importing this module under `python3 -I`.
- Candidate repository state (`tested_sha` / `source_sha`) is inspected solely as inert data via
  Git blob reads (`git ls-tree` / `git cat-file` / `git show` / `git diff`).
"""

from __future__ import annotations

import fnmatch
import hashlib
import inspect
import json
import os
import posixpath
import re
import subprocess
import tomllib
from pathlib import Path
from typing import Any

from ci_replay import live_shadow_plan as _lsp
from ci_replay.live_shadow_plan import run_live_plan_for_diff
from ci_replay.normalizer import normalize_replay_output
from ci_replay.obligation_auditor import audit_sample
from ci_replay.replay_runner import _changed_paths_from_git


PROJECTION_FIELDS: tuple[str, ...] = (
    "scope",
    "test_policy_changed",
    "execution_profile",
    "fast_plan_version",
    "fast_execution_version",
    "ordinary_execution",
    "ordinary_artifact_delivery_version",
    "ordinary_artifact_partition_version",
    "ordinary_dynamic_partition_version",
    "ordinary_controls_in_rust_baseline_version",
    "ordinary_main_fast_cache_writer_version",
    "contract_job_consolidation_version",
    "command_center_offline_version",
    "native_domain_consolidation_version",
    "workspace_support_direct_gate_version",
    "fleet_health_subcontracts_version",
    "fleet_health_oses",
    "fleet_health_checks",
    "oasis7_required_packages",
    "custody_execution_version",
    "custody_node_shards",
    "custody_compile_proof_version",
    "custody_policy_tests_version",
    "python_control_contract_version",
    "groups",
    "source_sha",
    "tested_sha",
    "policy_sha",
    "check_inventory_version",
    "fast_plan_exceptions",
)

_CONTROL_PATH_GLOBS: tuple[str, ...] = (
    "rust-toolchain*",
    "scripts/ci-*",
    "scripts/build-*",
    "*/world/artifacts/*",
    "world/artifacts/*",
    "scripts/check-local.py",
    "scripts/ci_process_runner.py",
    "ci/policy.toml",
    "ci/workflows/*",
    "third_party/oasis7-ci/*",
    "docker/ci-base/*",
)

_HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
_IDENT_RE = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_-]*$")
_NEW_CRATE_DIR_RE = re.compile(r"^crates/oasis7_[a-z0-9_]+$")


def load_policy_file(path: Path) -> dict[str, Any]:
    """Load a regular non-symlink TOML policy file, returning `{}` if absent."""
    if not path.is_file() or path.is_symlink():
        return {}
    return tomllib.loads(path.read_text(encoding="utf-8"))


def load_git_policy(workspace_dir: Path, rev: str) -> dict[str, Any]:
    """Load `ci/policy.toml` strictly from a regular-file blob in `rev` if `rev` is a valid commit."""
    if not rev:
        return load_policy_file(workspace_dir / "ci" / "policy.toml")
    chk = subprocess.run(
        ["git", "-C", str(workspace_dir), "rev-parse", "--verify", f"{rev}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if chk.returncode != 0:
        return load_policy_file(workspace_dir / "ci" / "policy.toml")
    ls_out = subprocess.run(
        ["git", "-C", str(workspace_dir), "ls-tree", rev, "--", "ci/policy.toml"],
        capture_output=True,
        text=True,
        check=False,
    )
    if ls_out.returncode != 0 or not ls_out.stdout.strip():
        return {}
    meta, rel = ls_out.stdout.strip().splitlines()[0].split("\t", 1)
    mode, obj_type, blob_sha = meta.split(" ", 2)
    if rel != "ci/policy.toml" or mode not in ("100644", "100755") or obj_type != "blob":
        return {}
    raw = subprocess.check_output(
        ["git", "-C", str(workspace_dir), "cat-file", "blob", blob_sha],
        text=True,
    )
    return tomllib.loads(raw)


def resolve_select_diff(
    workspace_dir: Path,
    base: str,
    source_head: str,
    test_head: str,
) -> tuple[list[str] | None, list[tuple[str, str]] | None, str | None, bool]:
    """Resolve changed paths and snapshot comparison pairs across direct or merge-commit heads."""
    p0, e0 = _changed_paths_from_git(workspace_dir, base, source_head)
    if not test_head or test_head == source_head:
        if e0 is not None:
            return None, None, e0, False
        return p0, [(base, source_head)], None, False
    try:
        s_oid = subprocess.check_output(
            ["git", "-C", str(workspace_dir), "rev-parse", f"{source_head}^{{commit}}"],
            text=True,
        ).strip()
        b_oid = subprocess.check_output(
            ["git", "-C", str(workspace_dir), "rev-parse", f"{base}^{{commit}}"],
            text=True,
        ).strip()
        parents = subprocess.check_output(
            ["git", "-C", str(workspace_dir), "show", "-s", "--format=%P", test_head],
            text=True,
        ).split()
        if len(parents) != 2 or parents[1] != s_oid:
            raise ValueError("tested commit is not a target/source merge")
        target = parents[0]
        mb = subprocess.check_output(
            ["git", "-C", str(workspace_dir), "merge-base", b_oid, target],
            text=True,
        ).strip()
        if mb != b_oid:
            raise ValueError("event base is not an ancestor of tested target")
        forks = subprocess.check_output(
            ["git", "-C", str(workspace_dir), "merge-base", "--all", target, s_oid],
            text=True,
        ).split()
        if len(forks) != 1:
            raise ValueError("ambiguous source/target merge base")
        s_base = forks[0]
        p1, e1 = _changed_paths_from_git(workspace_dir, s_base, s_oid)
        p2, e2 = _changed_paths_from_git(workspace_dir, target, test_head)
        if e1 is not None or e2 is not None:
            raise ValueError(e1 or e2)
        return list(dict.fromkeys(p1 + p2)), [(s_base, s_oid), (target, test_head)], None, False
    except Exception:
        if e0 is not None:
            return None, None, e0, True
        return list(dict.fromkeys(["Cargo.toml", *p0])), [(base, source_head)], None, True


def _resolve_viewer_prod_specs(
    workspace_dir: Path,
    scope_cfg: dict[str, Any],
    rev: str,
) -> tuple[dict[str, Any] | None, dict[str, Any] | None, str | None]:
    bin_name = (scope_cfg.get("artifact_build_contracts") or {}).get("viewer_binary", {}).get("bin")
    if not isinstance(bin_name, str) or not _IDENT_RE.fullmatch(bin_name):
        return None, None, None
    ws_str = str(workspace_dir)
    r_proc = subprocess.run(
        ["git", "-C", ws_str, "show", f"{rev}:Cargo.toml"],
        capture_output=True,
        text=True,
        check=False,
    )
    if r_proc.returncode != 0:
        return None, None, None
    r_doc = tomllib.loads(r_proc.stdout)
    mdirs: list[str] = []
    for pat in (r_doc.get("workspace") or {}).get("members") or ():
        if not isinstance(pat, str):
            continue
        pat = pat.rstrip("/")
        if pat.endswith("/*"):
            ls_p = subprocess.run(
                ["git", "-C", ws_str, "ls-tree", "-d", "--name-only", rev, f"{pat[:-2]}/"],
                capture_output=True,
                text=True,
                check=False,
            )
            if ls_p.returncode == 0:
                mdirs.extend(sorted(ln.strip() for ln in ls_p.stdout.splitlines() if ln.strip()))
        else:
            mdirs.append(pat)

    def _closure(fmap: dict[str, Any], init: list[str]) -> set[str]:
        en: set[str] = set()
        pend = list(init)
        while pend:
            nm = pend.pop()
            if nm in en or nm not in fmap:
                continue
            en.add(nm)
            vals = fmap[nm]
            if not isinstance(vals, list) or any(not isinstance(v, str) for v in vals):
                raise ValueError("invalid Cargo default feature closure")
            pend.extend(v for v in vals if v in fmap)
        return en

    owners = []
    for mdir in mdirs:
        mp = subprocess.run(
            ["git", "-C", ws_str, "show", f"{rev}:{mdir}/Cargo.toml"],
            capture_output=True,
            text=True,
            check=False,
        )
        if mp.returncode != 0:
            continue
        mdoc = tomllib.loads(mp.stdout)
        ptbl = mdoc.get("package") or {}
        pname = ptbl.get("name")
        if not isinstance(pname, str):
            continue
        lss = subprocess.run(
            ["git", "-C", ws_str, "ls-tree", "-r", "--name-only", rev, "--", f"{mdir}/src"],
            capture_output=True,
            text=True,
            check=False,
        )
        sfiles = {
            ln.strip()
            for ln in (lss.stdout if lss.returncode == 0 else "").splitlines()
            if ln.strip()
        }
        ebins = list(mdoc.get("bin") or ())
        enames = {b.get("name") for b in ebins if isinstance(b, dict)}
        bins = []
        for b in ebins:
            if not isinstance(b, dict) or not isinstance(b.get("name"), str):
                continue
            bc = dict(b)
            if "path" not in bc:
                for cd in (
                    f'src/bin/{b["name"]}.rs',
                    f'src/bin/{b["name"]}/main.rs',
                    "src/main.rs",
                ):
                    if f"{mdir}/{cd}" in sfiles:
                        bc["path"] = cd
                        break
            bins.append(bc)
        if ptbl.get("autobins", True) is not False and bin_name not in enames:
            for cd in (
                f"src/bin/{bin_name}.rs",
                f"src/bin/{bin_name}/main.rs",
                *(["src/main.rs"] if bin_name == pname else []),
            ):
                if f"{mdir}/{cd}" in sfiles:
                    bins.append({"name": bin_name, "path": cd})
                    break
        for tgt in bins:
            if tgt.get("name") == bin_name:
                owners.append((pname, mdir, mdoc, tgt, sfiles))
    if len(owners) != 1:
        return None, None, None
    pkg, mdir, mdoc, tgt, sfiles = owners[0]
    tp = tgt.get("path")
    rfs = tgt.get("required-features", [])
    fmap = mdoc.get("features") or {}
    if (
        not isinstance(tp, str)
        or posixpath.isabs(tp)
        or posixpath.normpath(tp) != tp
        or ".." in tp.split("/")
        or f"{mdir}/{tp}" not in sfiles
        or not isinstance(rfs, list)
        or any(not isinstance(v, str) for v in rfs)
    ):
        return None, None, None
    pspec = None
    if "test_tier_required" in fmap and set(rfs) <= _closure(fmap, ["default", "test_tier_required"]):
        pspec = {
            "version": 1,
            "package": pkg,
            "binary": bin_name,
            "features": ["test_tier_required"],
            "default_features": True,
        }
    dspec = None
    if (
        all(_IDENT_RE.fullmatch(v) for v in rfs)
        and set(rfs) <= set(fmap)
        and not (set(rfs) & {"test_tier_required", "test_tier_full"})
    ):
        en = _closure(fmap, ["default", *rfs])
        if not (en & {"test_tier_required", "test_tier_full"}):
            dspec = {
                "version": 1,
                "package": pkg,
                "binary": bin_name,
                "features": sorted(set(rfs)),
                "enabled_features": sorted(en),
                "default_features": True,
            }
    return pspec, dspec, mdir


def _is_viewer_production_owner_change(
    path: str,
    owner_mdir: str,
    viewer_bin: str | None = None,
) -> bool:
    if path in (f"{owner_mdir}/Cargo.toml", f"{owner_mdir}/build.rs"):
        return True
    src_prefix = f"{owner_mdir}/src/"
    if not (path.startswith(src_prefix) and path.endswith(".rs")):
        return False
    rel = path[len(owner_mdir) :]
    if "/tests/" in rel or rel.endswith(("_tests.rs", "/tests.rs", "_regressions.rs")):
        return False
    bin_prefix = f"{src_prefix}bin/"
    if path.startswith(bin_prefix) and viewer_bin:
        return path == f"{bin_prefix}{viewer_bin}.rs" or path.startswith(
            f"{bin_prefix}{viewer_bin}/"
        )
    return True


def _rewrite_selection_and_plan_output(
    rust_sel: dict[str, Any],
    rust_sel_path: Path,
    rust_out_path: Path,
) -> str:
    compact_sel = json.dumps(rust_sel, ensure_ascii=True, separators=(",", ":"))
    rust_sel_path.write_text(compact_sel + "\n", encoding="utf-8")
    rust_out_path.write_text(
        "\n".join(
            ("plan=" + compact_sel) if ln.startswith("plan=") else ln
            for ln in rust_out_path.read_text(encoding="utf-8").splitlines()
        )
        + "\n",
        encoding="utf-8",
    )
    return compact_sel


def _run_tier2_dual_pool_enforcement(
    *,
    profile: str,
    auth_dir: Path,
    rust_auth: Path,
    runner_temp: Path,
    step_summary: Path,
    bin_path: Path,
    fail_closed: Any,
) -> None:
    bridge_file = rust_auth / "scripts" / "governance" / "ci_baseline" / "tier2_live_bridge.py"
    if not bridge_file.is_file() or bridge_file.is_symlink():
        fail_closed("missing trusted tier2_live_bridge.py in policy_sha")
    from ci_baseline.tier2_live_bridge import run_live_tier2_partition_bridge

    t2_exec_mode = "candidate-full" if profile == "candidate-full" else "default"
    try:
        t2_res = run_live_tier2_partition_bridge(
            rust_auth,
            enable_dual_pool_override=True,
            execution_mode=t2_exec_mode,
            binary_path=bin_path,
        )
    except Exception as exc:
        fail_closed(f"tier2_live_bridge execution failed: {exc}")
    t2_plan = t2_res.get("partition_plan") if isinstance(t2_res.get("partition_plan"), dict) else {}
    t2_serial = (
        t2_plan.get("serial_timing_pool")
        if isinstance(t2_plan.get("serial_timing_pool"), dict)
        else {}
    )
    t2_serial_suites = t2_serial.get("suites")
    if (
        t2_plan.get("valid") is not True
        or t2_plan.get("enable_tier2_dual_pool") is not True
        or t2_plan.get("active_cutover") is not True
        or t2_plan.get("conservation_verified") is not True
        or t2_plan.get("disjointness_verified") is not True
        or t2_plan.get("within_wall_clock_budget") is not True
        or t2_serial.get("cargo_test_args") != ["--test-threads=1"]
        or t2_serial.get("exclusive_cpu_isolation") is not True
        or not isinstance(t2_serial_suites, list)
        or len(t2_serial_suites) == 0
    ):
        fail_closed(json.dumps({"tier2_dual_pool_gate_failed": t2_plan}, sort_keys=True))

    scope_path = rust_auth / "scripts" / "ci-required-scope.json"
    if not scope_path.is_file() or scope_path.is_symlink():
        scope_path = auth_dir / "ci-required-scope.json"
    scope_cfg = json.loads(scope_path.read_text(encoding="utf-8"))
    hc_path = rust_auth / "scripts" / "ci-ordinary-harness-costs.json"
    if not hc_path.is_file() or hc_path.is_symlink():
        hc_path = auth_dir / "ci-ordinary-harness-costs.json"
    if "ordinary_harness_costs" not in scope_cfg and hc_path.is_file() and not hc_path.is_symlink():
        scope_cfg.update(json.loads(hc_path.read_text(encoding="utf-8")))

    exact_by_sid: dict[str, tuple[str, str]] = {}
    filter_by_sid: dict[str, tuple[str, str]] = {}
    batch_bin_by_sid: dict[str, str] = {}
    deferred_map = scope_cfg.get("formal_deferred_ordinary_cases")
    if isinstance(deferred_map, dict):
        for b_name, selectors in sorted(deferred_map.items()):
            if isinstance(b_name, str) and isinstance(selectors, list):
                for idx, sel in enumerate(selectors):
                    if isinstance(sel, str) and sel.strip():
                        leaf = sel.rsplit("::", 1)[-1]
                        exact_by_sid[f"serial_timing_{b_name}_{idx}_{leaf}"] = (b_name, sel)
    t_rows: list[dict[str, Any]] = []
    for sec_key in ("ordinary_harness_costs", "ordinary_scale_contract"):
        sec_obj = scope_cfg.get(sec_key)
        if isinstance(sec_obj, dict):
            for c_rows in sec_obj.values():
                if isinstance(c_rows, list) and c_rows and isinstance(c_rows[0], dict):
                    t_rows.extend(c_rows)
    if not t_rows and isinstance(scope_cfg.get("ordinary_host_docker_targets"), list):
        t_rows = list(scope_cfg["ordinary_host_docker_targets"])
    for idx, row in enumerate(t_rows):
        if not isinstance(row, dict):
            continue
        pkg = str(row.get("package") or "pkg")
        t_name = str(row.get("target_name") or pkg)
        variant = str(row.get("variant") or "required")
        row_mode = str(row.get("mode") or ("exact" if row.get("selector") else "batch"))
        sel = str(row.get("selector") or "")
        sel_slug = sel.rsplit("::", 1)[-1] if sel else "all"
        for pfx in ("serial_timing", "parallel_suite"):
            raw_sid = f"{pfx}_{idx}_{pkg}_{t_name}_{variant}_{sel_slug}"
            norm_sid = "".join(ch if (ch.isalnum() or ch in "_-:") else "_" for ch in raw_sid)
            if sel and row_mode == "filter":
                filter_by_sid.setdefault(norm_sid, (t_name, sel))
            elif sel:
                exact_by_sid.setdefault(norm_sid, (t_name, sel))
            else:
                batch_bin_by_sid.setdefault(norm_sid, t_name)

    serial_formal_pairs: set[tuple[str, str]] = set()
    serial_exact_cases: set[str] = set()
    serial_filter_prefixes: set[str] = set()
    serial_binaries: set[str] = set()
    for s_item in t2_serial_suites:
        if not isinstance(s_item, dict):
            fail_closed(f"invalid serial_timing_pool suite entry: {s_item}")
        sid = str(s_item.get("suite_id") or "")
        b_name = str(s_item.get("binary_name") or "")
        if sid in exact_by_sid:
            mapped_bin, exact_sel = exact_by_sid[sid]
            serial_formal_pairs.add((mapped_bin, exact_sel))
            serial_formal_pairs.add((b_name, exact_sel))
            serial_exact_cases.add(exact_sel)
        elif sid in filter_by_sid:
            _, filt_sel = filter_by_sid[sid]
            serial_filter_prefixes.add(filt_sel)
        elif sid in batch_bin_by_sid:
            serial_binaries.add(batch_bin_by_sid[sid])
            if b_name:
                serial_binaries.add(b_name)
        else:
            fail_closed(f"unmapped serial_timing_pool suite_id: {sid}")

    auth_formal_path = auth_dir / "ci-formal-process-suites.json"
    if not auth_formal_path.is_file() or auth_formal_path.is_symlink():
        fail_closed("missing trusted ci-formal-process-suites.json in authority")
    formal_doc = json.loads(auth_formal_path.read_text(encoding="utf-8"))
    stripped_formal: list[str] = []
    par_cases = formal_doc.get("parallel_cases")
    if isinstance(par_cases, dict):
        serial_leaves_by_bin: dict[str, set[str]] = {}
        for fb, fsel in serial_formal_pairs:
            serial_leaves_by_bin.setdefault(fb, set()).add(fsel.rsplit("::", 1)[-1])
        for fb, cases_map in list(par_cases.items()):
            if not isinstance(cases_map, dict):
                continue
            for cname in list(cases_map.keys()):
                if (
                    (fb, cname) in serial_formal_pairs
                    or fb in serial_binaries
                    or cname.rsplit("::", 1)[-1] in serial_leaves_by_bin.get(fb, ())
                    or any(fp in cname for fp in serial_filter_prefixes)
                ):
                    cases_map.pop(cname, None)
                    stripped_formal.append(f"{fb}::{cname}")
        auth_formal_path.write_text(json.dumps(formal_doc, indent=2) + "\n", encoding="utf-8")

    t2_res["execution_enforcement"] = {
        "active": True,
        "cargo_test_args": ["--test-threads=1"],
        "exclusive_cpu_isolation": True,
        "serial_binaries": sorted(serial_binaries),
        "serial_exact_cases": sorted(serial_exact_cases),
        "serial_filter_prefixes": sorted(serial_filter_prefixes),
        "stripped_formal_parallel_cases": sorted(stripped_formal),
    }
    (runner_temp / "oasis7-ci-tier2-partition.json").write_text(
        json.dumps(t2_res, sort_keys=True, indent=2) + "\n",
        encoding="utf-8",
    )
    with step_summary.open("a", encoding="utf-8") as sf:
        sf.write(
            f"Tier-2 Dual-Pool Authority: serial={t2_plan.get('serial_suite_count')} "
            f"(--test-threads=1, formal_stripped={len(stripped_formal)}, "
            f"ordinary_exact={len(serial_exact_cases)}, ordinary_bins={len(serial_binaries)}), "
            f"parallel={t2_plan.get('parallel_suite_count')}, "
            f"total={t2_plan.get('discovered_suite_count')}, "
            f"budget_ok={t2_plan.get('within_wall_clock_budget')}\n"
        )


def run_trusted_rust_plan(
    *,
    policy_sha: str,
    range_base: str,
    source_sha: str,
    tested_sha: str,
    profile: str,
    auth_dir: Path,
    rust_auth: Path,
    workspace_dir: Path,
    runner_temp: Path,
    step_summary: Path,
    prebuilt_bin: str = "",
    ci_hotfix: bool = False,
    enable_tier2_bridge: bool = False,
) -> None:
    """Execute authoritative `oasis7-ci plan` selection from extracted `policy_sha` authority."""
    sel_path = runner_temp / "selection.json"
    if (
        profile == "pr-fast"
        and sel_path.is_file()
        and json.loads(sel_path.read_text(encoding="utf-8")).get("ci_hotfix_override") is True
    ):
        with step_summary.open("a", encoding="utf-8") as sf:
            sf.write("Rust Planner Authority: bypassed for policy-authorized ci_hotfix_override\n")
        return

    pol_doc = load_policy_file(rust_auth / "ci" / "policy.toml")
    cand_doc = load_git_policy(workspace_dir, tested_sha)
    pol_ff = pol_doc.get("feature_flags") if isinstance(pol_doc.get("feature_flags"), dict) else {}
    cand_ff = (
        cand_doc.get("feature_flags") if isinstance(cand_doc.get("feature_flags"), dict) else {}
    )
    pol_active = (
        pol_doc.get("carrier_kind") == "rust-cli-v1" and pol_ff.get("enable_rust_planner") is True
    )
    cand_active = (
        cand_doc.get("carrier_kind") == "rust-cli-v1" and cand_ff.get("enable_rust_planner") is True
    )

    is_full_prof = profile in ("periodic-full", "candidate-full")
    if is_full_prof:
        eff_changed: list[str] | None = []
        eff_cmps: list[tuple[str, str]] | None = None
        eff_diff_err: str | None = None
        eff_uncertain_merge = False
    else:
        eff_changed, eff_cmps, eff_diff_err, eff_uncertain_merge = resolve_select_diff(
            workspace_dir, range_base, source_sha, tested_sha
        )

    cand_only_release = (
        not is_full_prof
        and not eff_uncertain_merge
        and eff_diff_err is None
        and bool(eff_changed)
        and all(
            rp
            in {
                "ci/policy.toml",
                ".github/workflows/rust.yml",
                ".github/workflows/rust-full.yml",
            }
            or rp.startswith(("ci/workflows/", "third_party/oasis7-ci/", "docker/ci-base/"))
            for rp in (eff_changed or ())
        )
    )

    active = False
    if pol_active:
        active = True
        if cand_doc and not cand_active and cand_only_release:
            active = False
    elif cand_active:
        active = True

    if not active and not sel_path.is_file():
        raise SystemExit(
            "oasis7-ci plan authoritative gate failed: native planner inactive and legacy planner retired"
        )
    if not active:
        return

    out_txt = runner_temp / "selection-outputs.txt"

    def fail_closed(msg: str) -> None:
        sel_path.unlink(missing_ok=True)
        out_txt.unlink(missing_ok=True)
        raise SystemExit(f"oasis7-ci plan authoritative gate failed: {msg}")

    trusted_bundle = rust_auth / "third_party" / "oasis7-ci"
    bin_res_source = "prebuilt-fallback"
    bin_path: Path | None = None
    if (trusted_bundle / "RELEASE_MANIFEST.json").is_file():
        from ci_launcher.oasis7_ci_launcher import resolve_or_bootstrap_binary

        prebuilt_root = Path("/opt/oasis7-ci")
        use_prebuilt = prebuilt_root.is_dir()
        if use_prebuilt:
            try:
                tb_mf = json.loads(
                    (trusted_bundle / "RELEASE_MANIFEST.json").read_text(encoding="utf-8")
                )
                pb_mf_p = (
                    prebuilt_root / str(tb_mf.get("ci_version", "")) / "RELEASE_MANIFEST.json"
                )
                if pb_mf_p.is_file() and not pb_mf_p.is_symlink():
                    pb_mf = json.loads(pb_mf_p.read_text(encoding="utf-8"))
                    if not isinstance(pb_mf, dict) or (
                        pb_mf.get("source_tree_sha256") != tb_mf.get("source_tree_sha256")
                        or pb_mf.get("linux_x86_64_bin_sha256")
                        != tb_mf.get("linux_x86_64_bin_sha256")
                    ):
                        use_prebuilt = False
            except Exception:
                pass
        try:
            bin_res = resolve_or_bootstrap_binary(
                trusted_bundle,
                cache_root=runner_temp / "oasis7-ci-bin-cache",
                prebuilt_bin_dir=prebuilt_root if use_prebuilt else None,
                max_bootstrap_seconds=30.0,
            )
            bin_path = bin_res.binary_path
            bin_res_source = bin_res.resolution_source
        except Exception as exc:
            fail_closed(f"failed to resolve trusted policy_sha oasis7-ci bundle: {exc}")
    elif prebuilt_bin and Path(prebuilt_bin).is_file():
        bin_path = Path(prebuilt_bin)
    else:
        fail_closed("missing trusted oasis7-ci binary and frozen release bundle")
    assert bin_path is not None

    eff_dedup = (
        bool(cand_ff.get("enable_evidence_compile_dedup") is True)
        if (cand_doc and cand_only_release)
        else bool(
            pol_ff.get("enable_evidence_compile_dedup") is True
            or cand_ff.get("enable_evidence_compile_dedup") is True
        )
    )
    eff_flags = {
        "enable_inline_container_cache": bool(
            pol_ff.get("enable_inline_container_cache") is True
            or cand_ff.get("enable_inline_container_cache") is True
        ),
        "enable_rust_planner": True,
        "enable_evidence_compile_dedup": eff_dedup,
    }
    help_proc = subprocess.run(
        [str(bin_path), "plan", "--help"],
        capture_output=True,
        text=True,
        check=False,
        timeout=15.0,
    )
    supports_projection = (
        help_proc.returncode == 0
        and "--output-selection" in (help_proc.stdout or "")
        and hasattr(_lsp, "build_live_plan_request_toml")
        and hasattr(_lsp, "compare_selection_projection_shadow")
    )
    pol_sel_out = bool(pol_ff.get("enable_rust_selection_output") is True)
    cand_sel_out = bool(cand_ff.get("enable_rust_selection_output") is True)
    raw_sel_out = cand_sel_out if (cand_doc and cand_only_release) else pol_sel_out
    eff_sel_out = bool(supports_projection and raw_sel_out)

    sample_id = f"select-{profile}"
    rust_sel_path = runner_temp / "oasis7-ci-selection.json"
    rust_out_path = runner_temp / "oasis7-ci-selection-outputs.txt"
    changed_paths: list[str] = []
    req_kw: dict[str, Any] = {}
    req_toml = ""
    if supports_projection:
        if not is_full_prof and eff_diff_err is not None:
            fail_closed(f"failed to compute changed paths: {eff_diff_err}")
        changed_paths = eff_changed or []
        snap_cmps = eff_cmps
        req_kw = dict(
            policy_ref=policy_sha,
            changed_files=changed_paths,
            sample_id=sample_id,
            profile=profile,
            flags=eff_flags,
            base_ref=range_base,
            head_ref=source_sha,
            tested_ref=tested_sha,
            include_projection=True,
        )
        if (
            snap_cmps is not None
            and "snapshot_comparisons"
            in inspect.signature(_lsp.build_live_plan_request_toml).parameters
        ):
            req_kw["snapshot_comparisons"] = snap_cmps
        req_toml = _lsp.build_live_plan_request_toml(workspace_dir, **req_kw)
        req_path = runner_temp / "oasis7-ci-plan-request.toml"
        req_path.write_text(req_toml, encoding="utf-8")
        rust_sel_path.unlink(missing_ok=True)
        rust_out_path.unlink(missing_ok=True)
        plan_proc = subprocess.run(
            [
                str(bin_path),
                "plan",
                "--input",
                str(req_path),
                "--output-selection",
                str(rust_sel_path),
                "--github-output",
                str(rust_out_path),
                "--json",
            ],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        raw_plan = (
            json.loads(plan_proc.stdout)
            if (plan_proc.stdout or "").strip().startswith("{")
            else {}
        )
        res: dict[str, Any] = {
            "binary_resolution_source": bin_res_source,
            "changed_paths": changed_paths,
            "normalized": (
                normalize_replay_output(sample_id, raw_plan, default_carrier_kind="rust-cli-v1")
                if raw_plan
                else None
            ),
            "raw_rust_plan": raw_plan,
            "returncode": plan_proc.returncode,
            "sample_id": sample_id,
        }
    else:
        res = run_live_plan_for_diff(
            workspace_dir,
            base_ref=range_base,
            head_ref=tested_sha,
            policy_ref=policy_sha,
            profile=profile,
            sample_id=sample_id,
            flags=eff_flags,
            binary_path=bin_path,
        )
        res["binary_resolution_source"] = bin_res_source

    raw_plan = res.get("raw_rust_plan") if isinstance(res.get("raw_rust_plan"), dict) else {}
    if (
        res.get("returncode") != 0
        or raw_plan.get("status") != "ok"
        or raw_plan.get("rejected") is True
        or raw_plan.get("authority_mode") != "rust-authoritative"
        or raw_plan.get("active_cutover") is not True
    ):
        fail_closed(
            json.dumps(
                {
                    "returncode": res.get("returncode"),
                    "status": raw_plan.get("status"),
                    "rejected": raw_plan.get("rejected"),
                    "rejection_reason": raw_plan.get("rejection_reason"),
                    "authority_mode": raw_plan.get("authority_mode"),
                },
                sort_keys=True,
            )
        )

    r_flags = (
        raw_plan.get("rollout_flags") if isinstance(raw_plan.get("rollout_flags"), dict) else {}
    )
    dedup_cnt = raw_plan.get("deduped_count")
    dedup_rcpts = raw_plan.get("dedup_receipts")
    comp_chks = raw_plan.get("compile_checks")
    if eff_dedup and (
        r_flags.get("enable_evidence_compile_dedup") is not True
        or type(dedup_cnt) is not int
        or not isinstance(dedup_rcpts, list)
        or not isinstance(comp_chks, list)
        or (len(comp_chks) == 0 and (dedup_cnt != 0 or len(dedup_rcpts) != 0))
    ):
        fail_closed(
            json.dumps(
                {
                    "rollout_flags": r_flags,
                    "deduped_count": dedup_cnt,
                    "receipt_count": len(dedup_rcpts) if isinstance(dedup_rcpts, list) else -1,
                },
                sort_keys=True,
            )
        )

    ws_str = str(workspace_dir)
    if not is_full_prof and changed_paths:
        req_doc = tomllib.loads(req_toml)
        pkg_pfx_list = [
            f"{p['path_prefix'].rstrip('/')}/"
            for p in (req_doc.get("packages") or ())
            if isinstance(p, dict)
            and isinstance(p.get("path_prefix"), str)
            and p["path_prefix"].strip("/")
        ]
        if "Cargo.toml" in changed_paths and "scripts/ci-required-scope.json" in changed_paths:
            c_ws_p = subprocess.run(
                ["git", "-C", ws_str, "show", f"{tested_sha}:Cargo.toml"],
                capture_output=True,
                text=True,
                check=False,
            )
            c_sc_p = subprocess.run(
                ["git", "-C", ws_str, "show", f"{tested_sha}:scripts/ci-required-scope.json"],
                capture_output=True,
                text=True,
                check=False,
            )
            if c_ws_p.returncode == 0 and c_sc_p.returncode == 0:
                try:
                    c_members = (tomllib.loads(c_ws_p.stdout).get("workspace") or {}).get(
                        "members"
                    ) or ()
                    c_scope = json.loads(c_sc_p.stdout)
                    c_caps = (
                        c_scope.get("package_capabilities") if isinstance(c_scope, dict) else None
                    )
                    c_grps = c_scope.get("package_groups") if isinstance(c_scope, dict) else None
                except Exception:
                    c_members, c_caps, c_grps = (), None, None
                if isinstance(c_caps, dict) and isinstance(c_grps, dict):
                    for m_raw in c_members:
                        if not isinstance(m_raw, str):
                            continue
                        m_dir = m_raw.strip().rstrip("/")
                        if (
                            not _NEW_CRATE_DIR_RE.fullmatch(m_dir)
                            or f"{m_dir}/" in pkg_pfx_list
                        ):
                            continue
                        exp_pkg = m_dir.removeprefix("crates/")
                        if exp_pkg not in c_caps or exp_pkg not in c_grps:
                            continue
                        if (
                            subprocess.run(
                                ["git", "-C", ws_str, "cat-file", "-e", f"{range_base}:{m_dir}/Cargo.toml"],
                                capture_output=True,
                                check=False,
                            ).returncode
                            == 0
                        ):
                            continue
                        m_ls = subprocess.run(
                            ["git", "-C", ws_str, "ls-tree", tested_sha, "--", f"{m_dir}/Cargo.toml"],
                            capture_output=True,
                            text=True,
                            check=False,
                        )
                        if m_ls.returncode != 0 or not m_ls.stdout.startswith("100644 blob "):
                            continue
                        m_show = subprocess.run(
                            ["git", "-C", ws_str, "show", f"{tested_sha}:{m_dir}/Cargo.toml"],
                            capture_output=True,
                            text=True,
                            check=False,
                        )
                        if m_show.returncode != 0:
                            continue
                        try:
                            m_pkg = tomllib.loads(m_show.stdout).get("package") or {}
                        except Exception:
                            continue
                        if m_pkg.get("name") == exp_pkg and isinstance(
                            (m_pkg.get("metadata") or {}).get("ci"), dict
                        ):
                            pkg_pfx_list.append(f"{m_dir}/")
        pkg_pfxs = tuple(pkg_pfx_list)
        vp_pfxs = tuple(
            f"{vp['path_prefix'].rstrip('/')}/"
            for vp in (req_doc.get("vendor_patches") or ())
            if isinstance(vp, dict)
            and isinstance(vp.get("path_prefix"), str)
            and vp["path_prefix"].strip("/")
        )
        probe_paths = []
        for p in changed_paths:
            still_exists = (
                subprocess.run(
                    ["git", "-C", ws_str, "cat-file", "-e", f"{tested_sha}:{p}"],
                    capture_output=True,
                    check=False,
                ).returncode
                == 0
            )
            was_in_base = (
                subprocess.run(
                    ["git", "-C", ws_str, "cat-file", "-e", f"{range_base}:{p}"],
                    capture_output=True,
                    check=False,
                ).returncode
                == 0
            )
            if not still_exists and was_in_base:
                continue
            if any(p.startswith(pfx) for pfx in pkg_pfxs) or any(
                p.startswith(pfx) for pfx in vp_pfxs
            ):
                continue
            if (
                p
                in {
                    "Cargo.toml",
                    "Cargo.lock",
                    "rust-toolchain.toml",
                    ".gitattributes",
                    "AGENTS.md",
                }
                or p.startswith(
                    (
                        ".github/",
                        ".cargo/",
                        "third_party/oasis7-ci/",
                        "ci/workflows/",
                        "docker/ci-base/",
                        "doc/",
                        ".agents/",
                        "fixtures/action_serde_v2/",
                    )
                )
                or any(fnmatch.fnmatchcase(p, pat) for pat in _CONTROL_PATH_GLOBS)
            ):
                continue
            if p.endswith(("/Cargo.toml", "/Cargo.lock", "/build.rs")):
                probe_paths.append(p.rsplit("/", 1)[0] + "/__unregistered_dir_probe__")
            else:
                probe_paths.append(p)
        if probe_paths:
            chk_kw = dict(req_kw, changed_files=probe_paths, include_projection=False)
            chk_path = runner_temp / "oasis7-ci-unreg-check.toml"
            chk_path.write_text(
                _lsp.build_live_plan_request_toml(workspace_dir, **chk_kw), encoding="utf-8"
            )
            chk_proc = subprocess.run(
                [str(bin_path), "plan", "--input", str(chk_path), "--json"],
                capture_output=True,
                text=True,
                check=False,
                timeout=30.0,
            )
            chk_doc = (
                json.loads(chk_proc.stdout)
                if (chk_proc.stdout or "").strip().startswith("{")
                else {}
            )
            chk_reason = chk_doc.get("full_reason")
            if chk_proc.returncode != 0 or (
                isinstance(chk_reason, str)
                and chk_reason.startswith("unknown_or_unregistered_path:")
            ):
                fail_closed(
                    f'CI scope planning failed: {chk_reason or "unknown_or_unregistered_path"}; '
                    "register ownership and validation in the trusted baseline first"
                )

    if not supports_projection or not eff_sel_out:
        fail_closed(
            "native oasis7-ci planner requires --output-selection and enable_rust_selection_output=true"
        )
    if not rust_sel_path.is_file() or not rust_out_path.is_file():
        fail_closed("oasis7-ci plan did not emit --output-selection and --github-output artifacts")
    rust_sel = json.loads(rust_sel_path.read_text(encoding="utf-8"))
    scope_cfg = json.loads((auth_dir / "ci-required-scope.json").read_text(encoding="utf-8"))

    if (
        not is_full_prof
        and not ci_hotfix
        and "oasis7_required" in rust_sel.get("groups", ())
        and isinstance(rust_sel.get("ordinary_execution_contract"), dict)
        and rust_sel.get("ordinary_execution") != "inline"
        and "ordinary_fast_targets" not in rust_sel
    ):
        cmps_to_check = eff_cmps or [(range_base, tested_sha)]
        seen_pspec, seen_dspec, owner_mdir = None, None, None
        first_cmp = True
        for _, after_rev in cmps_to_check:
            ps, ds, md = _resolve_viewer_prod_specs(workspace_dir, scope_cfg, after_rev)
            if first_cmp:
                seen_pspec, seen_dspec, owner_mdir = ps, ds, md
                first_cmp = False
            else:
                if ps != seen_pspec:
                    fail_closed("CI scope planning failed: source/tested production build tuples differ")
                if ds != seen_dspec:
                    fail_closed(
                        "CI scope planning failed: source/tested default production build tuples differ"
                    )
        viewer_bin = (seen_pspec or seen_dspec or {}).get("binary")
        if owner_mdir and any(
            _is_viewer_production_owner_change(
                p, owner_mdir, viewer_bin if isinstance(viewer_bin, str) else None
            )
            for p in changed_paths
        ):
            if seen_pspec is not None:
                rust_sel["ordinary_production_binary"] = seen_pspec
            if seen_dspec is not None:
                rust_sel["ordinary_default_production_binary"] = seen_dspec
            rust_sel["ordinary_execution_contract"]["version"] = (
                3
                if "ordinary_default_production_binary" in rust_sel
                else (2 if "ordinary_production_binary" in rust_sel else 1)
            )
            _rewrite_selection_and_plan_output(rust_sel, rust_sel_path, rust_out_path)

    if (
        not enable_tier2_bridge
        and not is_full_prof
        and not ci_hotfix
        and rust_sel.get("scope") == "full"
        and rust_sel.get("ordinary_main_fast_cache_writer_version") != 1
        and rust_sel.get("ordinary_artifact_delivery_version") == 2
        and isinstance(rust_sel.get("ordinary_execution_contract"), dict)
        and rust_sel["ordinary_execution_contract"].get("build_container_eligible") is True
    ):
        req_fx = rust_sel["ordinary_execution_contract"].get("required_host_docker_wasm_fixtures")
        if (
            isinstance(req_fx, list)
            and req_fx
            and rust_sel["ordinary_execution_contract"].get("deferred_host_docker_wasm_fixtures")
            != req_fx
        ):
            rust_sel["ordinary_execution_contract"]["deferred_host_docker_wasm_fixtures"] = list(
                req_fx
            )
            if isinstance(res.get("normalized"), dict):
                res["normalized"]["deferred_host_docker_wasm_fixtures"] = list(req_fx)
            _rewrite_selection_and_plan_output(rust_sel, rust_sel_path, rust_out_path)

    if (
        isinstance(rust_sel.get("ordinary_execution_contract"), dict)
        and "packages" not in rust_sel["ordinary_execution_contract"]
        and isinstance(rust_sel.get("oasis7_required_packages"), list)
    ):
        rust_sel["ordinary_execution_contract"]["packages"] = {
            pkg: {}
            for pkg in rust_sel["oasis7_required_packages"]
            if isinstance(pkg, str) and pkg
        }
        _rewrite_selection_and_plan_output(rust_sel, rust_sel_path, rust_out_path)

    rust_contract_ver = (rust_sel.get("ordinary_execution_contract") or {}).get("version")
    expected_rust_ver = (
        3
        if "ordinary_default_production_binary" in rust_sel
        else (2 if "ordinary_production_binary" in rust_sel else 1)
    )
    if rust_contract_ver is not None and rust_contract_ver != expected_rust_ver:
        fail_closed(
            json.dumps(
                {
                    "production_contract_version_mismatch": {
                        "expected": expected_rust_ver,
                        "actual": rust_contract_ver,
                    }
                },
                sort_keys=True,
            )
        )

    if ci_hotfix and profile == "pr-fast":
        hf_kw = dict(req_kw, changed_files=["AGENTS.md"], snapshot_comparisons=None)
        hf_kw.pop("snapshot_comparisons", None)
        hf_req = runner_temp / "oasis7-ci-hotfix-plan-request.toml"
        hf_req.write_text(
            _lsp.build_live_plan_request_toml(workspace_dir, **hf_kw), encoding="utf-8"
        )
        hf_proc = subprocess.run(
            [
                str(bin_path),
                "plan",
                "--input",
                str(hf_req),
                "--output-selection",
                str(rust_sel_path),
                "--github-output",
                str(rust_out_path),
                "--json",
            ],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        if hf_proc.returncode != 0 or not rust_sel_path.is_file() or not rust_out_path.is_file():
            fail_closed("oasis7-ci plan failed while constructing ci-hotfix baseline plan")
        rust_sel = json.loads(rust_sel_path.read_text(encoding="utf-8"))
        all_groups = list(scope_cfg.get("groups", ()))
        chosen = {"baseline", "workflow_governance"}
        diff_set = set(changed_paths)
        for owner, spec in scope_cfg.get("python_control_contracts", {}).items():
            if isinstance(spec, dict) and (
                owner in diff_set or diff_set.intersection(spec.get("tests", ()))
            ):
                if spec.get("group") in all_groups:
                    chosen.add(spec["group"])
        if "packaging_contracts" in chosen and "macos_package_contract" in all_groups:
            chosen.add("macos_package_contract")
        rust_sel["scope"] = "targeted"
        rust_sel["groups"] = sorted(chosen)
        rust_sel["resources"] = sorted(
            {r for g in chosen for r in scope_cfg.get("resources", {}).get(g, ())}
        )
        rust_sel["ci_hotfix_override"] = True
        rust_sel["reasons"] = [
            "authorized ci-hotfix fast lane: narrowed to control-plane baseline and workflow_governance"
        ]
        if isinstance(rust_sel.get("architecture"), dict):
            rust_sel["architecture"]["mode"] = "targeted"
            rust_sel["architecture"]["packages"] = []
        compact_sel = json.dumps(rust_sel, ensure_ascii=True, separators=(",", ":"))
        rust_sel_path.write_text(compact_sel + "\n", encoding="utf-8")
        out_lines = []
        for line in rust_out_path.read_text(encoding="utf-8").splitlines():
            if line.startswith("plan="):
                out_lines.append("plan=" + compact_sel)
            elif line.startswith("run_rust_architecture="):
                out_lines.append("run_rust_architecture=false")
            elif line.startswith("run_"):
                gname = line.split("=", 1)[0].removeprefix("run_")
                out_lines.append(f"run_{gname}={str(gname in chosen).lower()}")
            else:
                out_lines.append(line)
        rust_out_path.write_text("\n".join(out_lines) + "\n", encoding="utf-8")
    else:
        aud_paths = res.get("changed_paths") or []
        if profile in ("candidate-full", "periodic-full"):
            if rust_sel.get("scope") != "explicit-full" or set(rust_sel.get("groups", ())) != set(
                scope_cfg.get("groups", ())
            ):
                fail_closed(
                    "full profile must select explicit-full with complete configured group inventory"
                )
        elif aud_paths:
            aud = audit_sample(
                {
                    "sample_id": sample_id,
                    "profile": profile,
                    "base_sha": range_base,
                    "head_sha": tested_sha,
                    "changed_paths": aud_paths,
                    "preserved_material_complete": True,
                    "expected_obligations": {"allow_scope_escalation": True},
                },
                res.get("normalized"),
                res.get("normalized"),
            )
            if aud.get("status") != "passed" or aud.get("coverage_regression_count", 0) != 0:
                fail_closed(json.dumps(aud, sort_keys=True))

    rust_sel_path.replace(sel_path)
    rust_out_path.replace(out_txt)
    sel_output_mode = "rust-authoritative"
    res["selection_output_mode"] = sel_output_mode
    (runner_temp / "oasis7-ci-plan.json").write_text(
        json.dumps(res, sort_keys=True, indent=2) + "\n", encoding="utf-8"
    )
    with step_summary.open("a", encoding="utf-8") as sf:
        sf.write(
            f"Rust Planner Authority: oasis7-ci {raw_plan.get('engine_version')} "
            f"({raw_plan.get('authority_mode')}, scope={raw_plan.get('scope')}, "
            f"audit=passed, selection_output={sel_output_mode}, bin_source={bin_res_source})\n"
        )

    if enable_tier2_bridge:
        pol_t2 = (
            pol_doc.get("carrier_kind") == "rust-cli-v1"
            and pol_ff.get("enable_tier2_dual_pool") is True
        )
        cand_t2 = (
            cand_doc.get("carrier_kind") == "rust-cli-v1"
            and cand_ff.get("enable_tier2_dual_pool") is True
        )
        t2_active = cand_t2 if (cand_doc and cand_only_release) else (pol_t2 or cand_t2)
        if t2_active:
            _run_tier2_dual_pool_enforcement(
                profile=profile,
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                runner_temp=runner_temp,
                step_summary=step_summary,
                bin_path=bin_path,
                fail_closed=fail_closed,
            )


def validate_selection_capabilities(plan: Any) -> dict[str, Any]:
    """Validate versioned capability flags in `selection.json` before projecting outputs."""
    if not isinstance(plan, dict):
        raise ValueError("complete selection must be an object")

    capability = "ordinary_main_fast_cache_writer_version"
    if capability in plan and (type(plan[capability]) is not int or plan[capability] != 1):
        raise ValueError("invalid ordinary main-fast cache writer capability")

    capability = "ordinary_dynamic_partition_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("ordinary_artifact_partition_version")) is not int
        or plan["ordinary_artifact_partition_version"] != 2
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
    ):
        raise ValueError("invalid ordinary dynamic partition capability")

    capability = "ordinary_controls_in_rust_baseline_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("ordinary_artifact_partition_version")) is not int
        or plan["ordinary_artifact_partition_version"] != 2
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
        or "fast_execution_version" in plan
        or plan.get("ordinary_execution") == "inline"
        or plan.get("ordinary_clippy_group") != "rust_baseline"
        or plan.get("ordinary_wasm_group") != "rust_baseline"
    ):
        raise ValueError("invalid ordinary controls in rust-baseline capability")

    capability = "contract_job_consolidation_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] not in (1, 2, 3, 4, 5, 6)
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
    ):
        raise ValueError("invalid contract job consolidation capability")

    capability = "command_center_offline_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("contract_job_consolidation_version")) is not int
        or plan["contract_job_consolidation_version"] not in (5, 6)
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
    ):
        raise ValueError("invalid command center offline capability")

    capability = "native_domain_consolidation_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
    ):
        raise ValueError("invalid native domain consolidation capability")

    capability = "workspace_support_direct_gate_version"
    if capability in plan:
        direct_ver = plan[capability]
        allowed_profiles = (
            ("pr-fast", "main-fast", "periodic-full", "candidate-full")
            if direct_ver == 3
            else ("pr-fast", "main-fast")
        )
        empty_v3 = (
            type(direct_ver) is int
            and direct_ver == 3
            and "workspace_support" not in plan.get("groups", [])
            and "workspace_support_partition_version" not in plan
            and "workspace_support_partitions" not in plan
            and "custody_execution_version" not in plan
        )
        if (
            type(direct_ver) is not int
            or direct_ver not in (1, 2, 3)
            or type(plan.get("fast_plan_version")) is not int
            or plan["fast_plan_version"] != 1
            or plan.get("execution_profile") not in allowed_profiles
            or (
                not empty_v3
                and (
                    type(plan.get("workspace_support_partition_version")) is not int
                    or plan["workspace_support_partition_version"] != 1
                )
            )
        ):
            raise ValueError("invalid direct workspace support gate capability")
        if (
            direct_ver in (1, 3)
            and not empty_v3
            and (
                plan.get("custody_execution_version") == 1
                or plan.get("workspace_support_partitions") != ["other"]
            )
        ):
            raise ValueError("invalid direct workspace support gate capability")
        if direct_ver == 2:
            if plan.get("custody_execution_version") == 1:
                if (
                    not isinstance(plan.get("workspace_support_partitions"), list)
                    or "custody" not in plan["workspace_support_partitions"]
                ):
                    raise ValueError("invalid direct workspace support gate capability")
            elif plan.get("workspace_support_partitions") != ["other"]:
                raise ValueError("invalid direct workspace support gate capability")

    capability = "custody_policy_tests_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("custody_compile_proof_version")) is not int
        or plan["custody_compile_proof_version"] != 1
        or type(plan.get("fast_plan_version")) is not int
        or plan["fast_plan_version"] != 1
        or plan.get("execution_profile") not in ("pr-fast", "main-fast")
        or plan.get("test_policy_changed") is not True
    ):
        raise ValueError("invalid custody policy tests capability")

    capability = "custody_compile_proof_version"
    if capability in plan and (
        type(plan[capability]) is not int
        or plan[capability] != 1
        or type(plan.get("custody_execution_version")) is not int
        or plan["custody_execution_version"] != 1
        or type(plan.get("workspace_support_partition_version")) is not int
        or plan["workspace_support_partition_version"] != 1
        or not (plan.get("test_policy_changed") is False or "custody_policy_tests_version" in plan)
    ):
        raise ValueError("invalid custody compile proof capability")

    fleet_keys = ("fleet_health_subcontracts_version", "fleet_health_oses", "fleet_health_checks")
    if any(key in plan for key in fleet_keys):
        oses = plan.get("fleet_health_oses")
        checks = plan.get("fleet_health_checks")
        allowed_oses = ("ubuntu-24.04", "windows-2022", "macos-15")
        allowed_checks = ("fleet_script", "hosted_access", "macos_signer", "host_cleanup")
        if (
            not all(key in plan for key in fleet_keys)
            or type(plan["fleet_health_subcontracts_version"]) is not int
            or plan["fleet_health_subcontracts_version"] != 1
            or not isinstance(oses, list)
            or not isinstance(checks, list)
            or any(not isinstance(item, str) or item not in allowed_oses for item in oses)
            or any(not isinstance(item, str) or item not in allowed_checks for item in checks)
            or len(oses) != len(set(oses))
            or len(checks) != len(set(checks))
        ):
            raise ValueError("invalid fleet-health subcontracts capability")

    if "test_policy_changed" in plan and type(plan["test_policy_changed"]) is not bool:
        raise ValueError("invalid test policy flag")

    return plan


def publish_workflow_projection(
    *,
    selection_path: Path,
    github_output_path: Path,
    emit_ordinary_fast_outputs: bool,
    standard_pr_runner: bool = False,
    repo_dir: Path | None = None,
) -> dict[str, Any]:
    """Validate `selection.json` and append the compact scheduling projection to `GITHUB_OUTPUT`."""
    raw = selection_path.read_bytes()
    plan = validate_selection_capabilities(json.loads(raw))
    projected = {key: plan[key] for key in PROJECTION_FIELDS if key in plan}
    projected.update(
        workflow_projection_version=1,
        selection_sha256=hashlib.sha256(raw).hexdigest(),
    )

    git_cwd = str(repo_dir) if repo_dir is not None else None
    fast_targets = plan.get("ordinary_fast_targets")
    runtime_lib_selected = isinstance(fast_targets, list) and any(
        isinstance(target, dict)
        and target.get("package") == "oasis7_runtime"
        and target.get("target_kind") == "lib"
        and target.get("target_name") == "oasis7_runtime"
        for target in fast_targets
    )

    with github_output_path.open("a", encoding="utf-8") as output:
        output.write("plan=" + json.dumps(projected, separators=(",", ":")) + "\n")
        if emit_ordinary_fast_outputs:
            output.write("ordinary_runtime_lib_selected=" + str(runtime_lib_selected).lower() + "\n")

        signer_image_eligible = (
            plan.get("scope") == "targeted"
            and "workspace_support" in plan.get("groups", [])
            and plan.get("execution_profile") in ("pr-fast", "main-fast")
            and type(plan.get("fast_plan_version")) is int
            and plan["fast_plan_version"] == 1
            and type(plan.get("workspace_support_direct_gate_version")) is int
            and plan["workspace_support_direct_gate_version"] in (1, 2, 3)
            and plan.get("test_policy_changed") is False
            and type(plan.get("workspace_support_profile_version")) is int
            and plan["workspace_support_profile_version"] == 1
            and type(plan.get("workspace_support_partition_version")) is int
            and plan["workspace_support_partition_version"] == 1
            and plan.get("workspace_support_partitions") == ["other"]
        )
        profiles = plan.get("workspace_support_profiles")
        signer_only = signer_image_eligible and profiles == ["oasis7_local_signer"]
        signer_context = signer_image_eligible and profiles == [
            "oasis7_context",
            "oasis7_local_signer",
        ]
        output.write("workspace_support_signer_only=" + str(signer_only).lower() + "\n")
        output.write("workspace_support_signer_context=" + str(signer_context).lower() + "\n")
        signer_protocol = signer_image_eligible and profiles in (
            ["oasis7_local_signer", "oasis7_signer_protocol"],
            ["oasis7_context", "oasis7_local_signer", "oasis7_signer_protocol"],
        )
        output.write("workspace_support_signer_protocol=" + str(signer_protocol).lower() + "\n")

        support_contract = plan.get("workspace_support_execution_contract")
        image_profiles = None
        if isinstance(support_contract, dict) and isinstance(
            support_contract.get("image_profiles"), list
        ):
            image_profiles = {
                p for p in support_contract["image_profiles"] if isinstance(p, str)
            }
        elif isinstance(profiles, list):
            image_profiles = {
                p
                for p in profiles
                if isinstance(p, str)
                and p not in {"oasis7_game_client", "oasis7_local_signer"}
            }

        tested_oid = plan.get("tested_sha")
        driver_supports_split = False
        cand_has_seed_and_rest = False
        if isinstance(tested_oid, str) and _HEX40_RE.fullmatch(tested_oid):
            try:
                driver_src = subprocess.check_output(
                    ["git", "show", f"{tested_oid}:scripts/ci-tests.sh"],
                    cwd=git_cwd,
                    stderr=subprocess.DEVNULL,
                    text=True,
                )
                cand_scope = json.loads(
                    subprocess.check_output(
                        ["git", "show", f"{tested_oid}:scripts/ci-required-scope.json"],
                        cwd=git_cwd,
                        stderr=subprocess.DEVNULL,
                        text=True,
                    )
                )
                cand_caps = (
                    cand_scope.get("package_capabilities")
                    if isinstance(cand_scope, dict)
                    else None
                )
                cand_non_host = {
                    pkg
                    for pkg, entry in (cand_caps or {}).items()
                    if isinstance(entry, dict)
                    and isinstance(sp := entry.get("support_profile"), dict)
                    and sp.get("requires_host_runner") is False
                }
                driver_supports_split = (
                    "image-action-seed" in driver_src and "image-rest" in driver_src
                )
                cand_has_seed_and_rest = (
                    "action_seed_codegen" in cand_non_host
                    and len(cand_non_host - {"action_seed_codegen"}) >= 1
                )
            except (OSError, subprocess.SubprocessError, ValueError):
                driver_supports_split = False
                cand_has_seed_and_rest = False

        split_action_seed = (
            driver_supports_split
            and cand_has_seed_and_rest
            and "workspace_support" in plan.get("groups", [])
            and not (signer_only or signer_context or signer_protocol)
            and (
                plan.get("scope") in ("full", "explicit-full")
                or (
                    plan.get("scope") == "targeted"
                    and image_profiles is not None
                    and "action_seed_codegen" in image_profiles
                    and len(image_profiles - {"action_seed_codegen"}) >= 1
                )
            )
        )
        output.write("workspace_support_split_action_seed=" + str(split_action_seed).lower() + "\n")

        contract = plan.get("ordinary_execution_contract")
        if isinstance(contract, dict) and type(contract.get("candidate_container_eligible")) is bool:
            ordinary_candidate_image = contract["candidate_container_eligible"]
        else:
            risk_targets = plan.get("ordinary_risk_targets")
            ordinary_candidate_image = (
                type(plan.get("fast_plan_version")) is int
                and plan["fast_plan_version"] == 1
                and plan.get("execution_profile") in ("pr-fast", "main-fast")
                and plan.get("test_policy_changed") is False
                and "ordinary_full_fast_targets" not in plan
                and (
                    risk_targets is None
                    or (
                        isinstance(risk_targets, list)
                        and all(
                            isinstance(target, dict)
                            and target.get("target_kind") == "test"
                            and (
                                target.get("package") not in ("oasis7_chain_runtime", "oasis7_chain_entry")
                                or plan.get("scope") not in ("full", "explicit-full")
                            )
                            for target in risk_targets
                        )
                    )
                )
            )
        output.write("ordinary_candidate_image=" + str(ordinary_candidate_image).lower() + "\n")

        if emit_ordinary_fast_outputs:
            if (
                isinstance(contract, dict)
                and type(contract.get("build_container_eligible")) is bool
            ):
                ordinary_build_image = contract["build_container_eligible"]
            else:
                ordinary_build_image = ordinary_candidate_image
            output.write("ordinary_build_image=" + str(ordinary_build_image).lower() + "\n")

            if isinstance(contract, dict) and isinstance(
                contract.get("host_docker_partitions"), list
            ):
                ordinary_host_docker_partitions = contract["host_docker_partitions"]
            else:
                ordinary_host_docker_partitions = (
                    []
                    if ordinary_candidate_image
                    else ["native-0", "native-1", "native-2", "native-3"]
                )
            output.write(
                "ordinary_host_docker_partitions="
                + json.dumps(ordinary_host_docker_partitions, separators=(",", ":"))
                + "\n"
            )

            if isinstance(contract, dict) and isinstance(
                contract.get("deferred_host_docker_wasm_fixtures"), list
            ):
                ordinary_deferred_wasm_fixtures = contract["deferred_host_docker_wasm_fixtures"]
            else:
                ordinary_deferred_wasm_fixtures = []
            output.write(
                "ordinary_deferred_wasm_fixtures="
                + json.dumps(ordinary_deferred_wasm_fixtures, separators=(",", ":"))
                + "\n"
            )

            runtime_fast_bundle = (
                standard_pr_runner
                and plan.get("execution_profile") == "pr-fast"
                and plan.get("scope") == "targeted"
                and type(plan.get("fast_execution_version")) is int
                and plan["fast_execution_version"] == 1
                and plan.get("ordinary_execution") == "inline"
                and plan.get("ordinary_partitions") == ["all"]
                and plan.get("test_policy_changed") is False
                and plan.get("oasis7_required_wasm_packages") == []
                and "ordinary_artifact_partition_version" not in plan
                and "ordinary_artifact_delivery_version" not in plan
                and runtime_lib_selected
                and isinstance(fast_targets, list)
                and len(fast_targets) == 1
                and isinstance(contract, dict)
                and contract.get("mode") == "inline"
                and contract.get("candidate_container_eligible") is True
                and contract.get("build_container_eligible") is True
                and contract.get("host_docker_partitions") == []
                and contract.get("deferred_host_docker_wasm_fixtures") == []
            )
            output.write(
                "ordinary_runtime_fast_bundle_v1=" + str(runtime_fast_bundle).lower() + "\n"
            )

            raw_fleet_oses = plan.get("fleet_health_oses")
            if (
                type(plan.get("fleet_health_subcontracts_version")) is int
                and plan["fleet_health_subcontracts_version"] == 1
                and plan.get("scope") not in ("full", "explicit-full")
                and isinstance(raw_fleet_oses, list)
                and raw_fleet_oses
            ):
                fleet_health_oses = [item for item in raw_fleet_oses if item != "macos-15"]
                if not fleet_health_oses:
                    fleet_health_oses = ["ubuntu-24.04"]
            else:
                fleet_health_oses = []
            output.write(
                "fleet_health_oses="
                + json.dumps(fleet_health_oses, separators=(",", ":"))
                + "\n"
            )

    return projected


def publish_workflow_projection_from_env(*, emit_ordinary_fast_outputs: bool) -> dict[str, Any]:
    """Convenience entrypoint for YAML `Publish workflow scheduling projection` steps."""
    runner_temp = Path(os.environ["RUNNER_TEMP"])
    return publish_workflow_projection(
        selection_path=runner_temp / "selection.json",
        github_output_path=Path(os.environ["GITHUB_OUTPUT"]),
        emit_ordinary_fast_outputs=emit_ordinary_fast_outputs,
        standard_pr_runner=(os.environ.get("STANDARD_PR_RUNNER") == "true"),
    )


def resolve_legacy_support_fixture_required(
    *,
    tested_sha: str,
    selection_path: Path,
    github_output_path: Path,
    repo_dir: Path | None = None,
) -> bool:
    """Evaluate `legacy-support-image-contract` `fixture_required` output identically across workflows."""
    plan = json.loads(selection_path.read_bytes())
    if not isinstance(plan, dict) or plan.get("scope") not in ("targeted", "full", "explicit-full"):
        raise ValueError("invalid workspace support plan scope")
    groups = plan["groups"]
    if not isinstance(groups, list) or any(not isinstance(group, str) for group in groups):
        raise ValueError("invalid workspace support plan groups")
    profiles: list[Any] = []
    legacy = plan.get("custody_execution_version") != 1 and plan.get(
        "workspace_support_direct_gate_version"
    ) not in (1, 2, 3)
    if legacy and plan["scope"] == "full":
        raw = subprocess.check_output(
            ["git", "show", f"{tested_sha}:scripts/ci-required-scope.json"],
            cwd=str(repo_dir) if repo_dir is not None else None,
        )
        config = json.loads(raw)
        for capability in config["package_capabilities"].values():
            profile = capability.get("support_profile")
            if isinstance(profile, dict):
                profiles.append(profile["profile_id"])
        if not profiles:
            raise ValueError("missing full workspace support profile inventory")
    elif legacy and "workspace_support" in groups:
        contract = plan["workspace_support_execution_contract"]
        if type(contract["version"]) is not int or contract["version"] != 1:
            raise ValueError("unknown workspace support execution contract")
        profiles = contract["partitions"].get("other", [])
    if (
        not isinstance(profiles, list)
        or any(not isinstance(value, str) or not value for value in profiles)
        or len(set(profiles)) != len(profiles)
    ):
        raise ValueError("invalid effective workspace support profiles")
    required = "oasis7_game_client" in profiles
    with github_output_path.open("a", encoding="utf-8") as output:
        output.write(f"fixture_required={str(required).lower()}\n")
    return required
