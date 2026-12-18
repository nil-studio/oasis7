"""Bidirectional Python <-> Rust parity tests for oasis7-ci cache-archive vs scripts/ci-cache-archive.py."""
from __future__ import annotations

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


REPO_ROOT = Path(__file__).resolve().parents[3]


def _load_py_archive():
    spec = importlib.util.spec_from_file_location(
        "ci_workspace_cache", REPO_ROOT / "scripts/ci-workspace-cache.py"
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.archive


class CacheArchiveRustParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.py_arch = _load_py_archive()
        bin_cand = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"
        if not bin_cand.is_file():
            subprocess.run(
                ["cargo", "build", "--manifest-path", str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml")],
                check=True,
            )
        cls.bin_path = bin_cand

    def _create_staged_fixture(self, root: Path) -> Path:
        staged = root / "staged"
        deps = staged / "target/debug/deps"
        deps.mkdir(parents=True)
        data1 = b"rust-unit-one-" * 200
        data2 = b"rust-unit-two-" * 150
        sha1 = hashlib.sha256(data1).hexdigest()
        sha2 = hashlib.sha256(data2).hexdigest()

        f1 = deps / "libone-1111111111111111.rlib"
        f1_alias = staged / "target/debug/libone.rlib"
        f2 = deps / "libtwo-2222222222222222.rlib"
        f1.write_bytes(data1)
        os.link(f1, f1_alias)
        f2.write_bytes(data2)

        ts_ns = 1_710_000_000_555_000_000
        for p, mode in ((f1, 0o644), (f2, 0o640), (deps, 0o755)):
            os.chmod(p, mode)
            os.utime(p, ns=(ts_ns, ts_ns))

        manifest = {
            "directories": {
                "debug/deps": {"mode": 0o755, "mtime_ns": ts_ns},
            },
            "files": {
                "debug/deps/libone-1111111111111111.rlib": {
                    "bytes": len(data1),
                    "mode": 0o644,
                    "mtime_ns": ts_ns,
                    "sha256": sha1,
                },
                "debug/libone.rlib": {
                    "bytes": len(data1),
                    "mode": 0o644,
                    "mtime_ns": ts_ns,
                    "sha256": sha1,
                },
                "debug/deps/libtwo-2222222222222222.rlib": {
                    "bytes": len(data2),
                    "mode": 0o640,
                    "mtime_ns": ts_ns,
                    "sha256": sha2,
                },
            },
        }
        (staged / "manifest.json").write_text(
            json.dumps(manifest, sort_keys=True) + "\n", encoding="utf-8"
        )
        return staged

    def test_rust_pack_python_unpack_and_python_pack_rust_unpack_and_upload_bound(self) -> None:
        with tempfile.TemporaryDirectory() as tmp_str:
            tmp = Path(tmp_str).resolve()
            staged_rs = self._create_staged_fixture(tmp / "case_rs")
            rs_arch_dir = tmp / "case_rs/cache"
            rs_arch_dir.mkdir(parents=True)
            rs_archive = rs_arch_dir / "workspace-units.tar.zst"

            # 1. Pack in Rust -> Unpack in Python!
            pack_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "cache-archive",
                    "pack",
                    "--staged",
                    str(staged_rs),
                    "--archive",
                    str(rs_archive),
                    "--compact",
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            rs_pack_rep = json.loads(pack_proc.stdout)
            py_extract = tmp / "case_rs/py_extract"
            py_extract.mkdir()
            py_unp_rep = self.py_arch.unpack_archive(rs_archive, py_extract)
            for k in (
                "archive_codec",
                "archive_logical_bytes",
                "archive_payload_bytes",
                "archive_deduplicated_bytes",
                "archive_alias_count",
                "archive_bytes",
            ):
                self.assertEqual(rs_pack_rep[k], py_unp_rep[k], k)
            self.assertEqual(
                (py_extract / "target/debug/deps/libone-1111111111111111.rlib").stat().st_ino,
                (py_extract / "target/debug/libone.rlib").stat().st_ino,
            )

            # 2. Pack in Python -> Unpack in Rust!
            staged_py = self._create_staged_fixture(tmp / "case_py")
            py_arch_dir = tmp / "case_py/cache"
            py_arch_dir.mkdir(parents=True)
            py_archive = py_arch_dir / "workspace-units.tar.zst"
            py_pack_rep = self.py_arch.pack_archive(staged_py, py_archive, compact=True)

            rs_extract = tmp / "case_py/rs_extract"
            rs_extract.mkdir()
            unp_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "cache-archive",
                    "unpack",
                    "--archive",
                    str(py_archive),
                    "--destination",
                    str(rs_extract),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            rs_unp_rep = json.loads(unp_proc.stdout)
            for k in (
                "archive_codec",
                "archive_logical_bytes",
                "archive_payload_bytes",
                "archive_deduplicated_bytes",
                "archive_alias_count",
                "archive_bytes",
            ):
                self.assertEqual(rs_unp_rep[k], py_pack_rep[k], k)
            self.assertEqual(
                (rs_extract / "target/debug/deps/libone-1111111111111111.rlib").stat().st_ino,
                (rs_extract / "target/debug/libone.rlib").stat().st_ino,
            )

            # 3. Exact upload_bound parity
            clean_env = {k: v for k, v in os.environ.items() if k != "GITHUB_WORKSPACE"}
            old_gw = os.environ.pop("GITHUB_WORKSPACE", None)
            try:
                py_ub = self.py_arch.upload_bound(py_archive, root=tmp)
            finally:
                if old_gw is not None:
                    os.environ["GITHUB_WORKSPACE"] = old_gw
            rs_ub_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "cache-archive",
                    "upload-bound",
                    "--archive",
                    str(py_archive),
                    "--root",
                    str(tmp),
                ],
                env=clean_env,
                capture_output=True,
                text=True,
                check=True,
            )
            rs_ub = json.loads(rs_ub_proc.stdout)
            self.assertEqual(rs_ub, py_ub)


if __name__ == "__main__":
    unittest.main()
