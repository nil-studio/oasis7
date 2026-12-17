"""Parity tests comparing oasis7-ci workspace-cache against scripts/ci-workspace-cache.py and ci-cache-policy.py."""
from __future__ import annotations

import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from scripts.governance.ci_gate.workspace_cache_policy import dump_workspace_cache_policy_json


REPO_ROOT = Path(__file__).resolve().parents[3]


def _load_script(name: str, rel: str):
    spec = importlib.util.spec_from_file_location(name, REPO_ROOT / rel)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class WorkspaceCacheRustParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.py_cache = _load_script("py_ws_cache", "scripts/ci-workspace-cache.py")
        cls.py_policy = _load_script("py_cache_pol", "scripts/ci-cache-policy.py")
        bin_cand = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"
        if not bin_cand.is_file():
            subprocess.run(
                ["cargo", "build", "--manifest-path", str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml")],
                check=True,
            )
        cls.bin_path = bin_cand

    def test_ordinary_identity_and_writer_policy_exact_parity(self) -> None:
        source_sha = "38969bea559bafa8e247ff2014f6bf572b98b574"
        sample_cfg = {
            "scope": "ordinary",
            "selection": "libraries",
            "cache_schema": 2,
            "member_manifests": ["crates/a/Cargo.toml", "crates/b/Cargo.toml"],
            "platform": {"os": "Linux", "arch": "x86_64", "image": "ubuntu24"},
            "rustc": "rustc 1.96.0 (ac68faa20 2026-05-25)\n",
            "cargo": "cargo 1.96.0\n",
            "wasm_rustc": None,
            "variants": [
                ["default", ["cargo", "test", "-p", "b", "-p", "a", "--features", "feat_z,feat_a"], ["f2", "f1"]],
                ["extra", ["cargo", "check", "-p", "a", "--features", "k m, a"], []],
            ],
            "environment": {"CARGO_INCREMENTAL": "0", "RUST_TOOLCHAIN": "1.96.0"},
            "files": {".cargo/config.toml": "1" * 64, "rust-toolchain.toml": "2" * 64},
            "root_manifest": {
                "workspace": {"resolver": "2", "dependencies": {"serde": "1.0"}},
                "profile": {"dev": {"debug": 0}},
            },
            "dependency_graph": {"a": ['{"features": [], "name": "b"}']},
        }
        py_id = self.py_cache.ordinary_identity(copy.deepcopy(sample_cfg), source_sha)

        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str)
            pol_p = tmp / "policy.json"
            pol_p.write_text(dump_workspace_cache_policy_json(), encoding="utf-8")
            inp_p = tmp / "id_in.json"
            inp_p.write_text(
                json.dumps(
                    {
                        "scope": "ordinary",
                        "source_sha": source_sha,
                        "configuration": sample_cfg,
                    }
                ),
                encoding="utf-8",
            )
            proc = subprocess.run(
                [
                    str(self.bin_path),
                    "workspace-cache",
                    "identity",
                    "--policy",
                    str(pol_p),
                    "--input",
                    str(inp_p),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            rs_id = json.loads(proc.stdout)
            self.assertEqual(rs_id, py_id)

            # Compare writer_policy across multiple scenarios (allowed, existing key, headroom, ECS migration)
            entries = [
                {
                    "id": 11,
                    "ref": "refs/heads/main",
                    "key": py_id["prefix"] + ("c" * 40),
                    "size_in_bytes": 400_000_000,
                    "version": "v1",
                    "created_at": "2026-12-17T01:00:00Z",
                },
                {
                    "id": 12,
                    "ref": "refs/heads/main",
                    "key": f"ecs-workspace-v2-{'d' * 64}-{'e' * 40}",
                    "size_in_bytes": 4_900_000_000,
                    "version": "v1",
                    "created_at": "2026-12-17T02:00:00Z",
                },
            ]
            ent_p = tmp / "entries.json"
            ent_p.write_text(json.dumps(entries), encoding="utf-8")

            cases = [
                (py_id["key"], 250_000_000, 20_000_000_000, 0),
                (py_id["prefix"] + ("c" * 40), 250_000_000, 20_000_000_000, 0),
                (f"formal-debug-workspace-v1-{'9' * 64}-{source_sha}", 300_000_000, 5_600_000_000, 0),
                (f"ecs-workspace-v2-{'8' * 64}-{source_sha}", 500_000_000, 20_000_000_000, 100_000_000),
            ]
            for key_case, up_b, lim_b, res_b in cases:
                py_wp = self.py_policy.writer_policy(
                    entries, key_case, up_b, lim_b, reserved_repository_bytes=res_b
                )
                rs_wp_proc = subprocess.run(
                    [
                        str(self.bin_path),
                        "workspace-cache",
                        "writer-policy",
                        "--policy",
                        str(pol_p),
                        "--entries-file",
                        str(ent_p),
                        "--key",
                        key_case,
                        "--upload-bytes",
                        str(up_b),
                        "--limit-bytes",
                        str(lim_b),
                        "--reserved-bytes",
                        str(res_b),
                    ],
                    capture_output=True,
                    text=True,
                    check=True,
                )
                rs_wp = json.loads(rs_wp_proc.stdout)
                self.assertEqual(rs_wp, py_wp)

    def test_bounded_library_state_exact_parity(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str)
            pol_p = tmp / "policy.json"
            pol_p.write_text(dump_workspace_cache_policy_json(), encoding="utf-8")
            target = tmp / "target"
            (target / "debug/.fingerprint/pkg_old-1111111111111111").mkdir(parents=True)
            (target / "debug/.fingerprint/pkg_new-2222222222222222").mkdir(parents=True)
            (target / "debug/build/pkg_gen-3333333333333333").mkdir(parents=True)
            (target / "debug/.fingerprint/pkg_gen-3333333333333333").mkdir(parents=True)
            (target / "debug/deps").mkdir(parents=True)

            f_old_fp = target / "debug/.fingerprint/pkg_old-1111111111111111/lib"
            f_new_fp = target / "debug/.fingerprint/pkg_new-2222222222222222/lib"
            f_gen_fp = target / "debug/.fingerprint/pkg_gen-3333333333333333/build"
            f_gen_out = target / "debug/build/pkg_gen-3333333333333333/output"
            f_old_rm = target / "debug/deps/libpkg_old-1111111111111111.rlib"
            f_new_rm = target / "debug/deps/libpkg_new-2222222222222222.rlib"
            f_pub_alias = target / "debug/libpkg_old.rlib"
            f_pub_dep = target / "debug/libpkg_old.d"

            f_old_fp.write_bytes(b"fp1")
            f_new_fp.write_bytes(b"fp2")
            f_gen_fp.write_bytes(b"fp3")
            f_gen_out.write_bytes(b"gen" * 10)
            f_old_rm.write_bytes(b"o" * 200)
            f_new_rm.write_bytes(b"n" * 600)
            os.link(f_old_rm, f_pub_alias)
            f_pub_dep.write_bytes(b"dep")
            os.utime(f_old_fp, ns=(1_000_000_000, 1_000_000_000))
            os.utime(f_old_rm, ns=(1_000_000_000, 1_000_000_000))
            os.utime(f_pub_dep, ns=(1_000_000_000, 1_000_000_000))
            os.utime(f_new_fp, ns=(2_000_000_000, 2_000_000_000))
            os.utime(f_new_rm, ns=(2_000_000_000, 2_000_000_000))

            state = {
                "schema_version": 2,
                "complete": True,
                "selection": "libraries",
                "target": str(target),
                "files": [
                    "debug/build/pkg_gen-3333333333333333/output",
                    "debug/deps/libpkg_old-1111111111111111.rlib",
                    "debug/deps/libpkg_new-2222222222222222.rlib",
                    "debug/libpkg_old.rlib",
                    "debug/libpkg_old.d",
                ],
                "directories": [
                    "debug/.fingerprint/pkg_old-1111111111111111",
                    "debug/.fingerprint/pkg_new-2222222222222222",
                    "debug/.fingerprint/pkg_gen-3333333333333333",
                    "debug/build/pkg_gen-3333333333333333",
                ],
                "ordinary_baseline_units": [
                    "debug/.fingerprint/pkg_old-1111111111111111",
                    "debug/.fingerprint/pkg_new-2222222222222222",
                ],
            }
            py_report: dict[str, object] = {}
            py_chosen = self.py_cache.bounded_library_state(copy.deepcopy(state), 500, py_report)

            st_p = tmp / "state.json"
            st_p.write_text(json.dumps(state), encoding="utf-8")
            rs_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "workspace-cache",
                    "bounded-select",
                    "--policy",
                    str(pol_p),
                    "--state-file",
                    str(st_p),
                    "--maximum-bytes",
                    "500",
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            rs_out = json.loads(rs_proc.stdout)
            self.assertEqual(rs_out["report"], py_report)
            self.assertEqual(rs_out["state"], py_chosen)


if __name__ == "__main__":
    unittest.main()
