#!/usr/bin/env python3
"""Verify the fixed network source, consolidated vendor/ shims, and SHA-256 provenance."""
import hashlib
import json
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]
REVISION = "2cb3c04346fdcb0ecf6717728664602378edac13"
URL = "https://github.com/libp2p/rust-libp2p"


class NetworkSourceContract(unittest.TestCase):
    def test_shared_facade_and_lock_sources(self):
        node_manifest = tomllib.loads((ROOT / "crates/oasis7_node/Cargo.toml").read_text())
        self.assertNotIn("libp2p", node_manifest["dependencies"])
        self.assertIn("oasis7_node_network/libp2p", node_manifest["features"]["libp2p"])
        for crate in ("oasis7_net", "oasis7_node_network"):
            manifest = tomllib.loads((ROOT / "crates" / crate / "Cargo.toml").read_text())
            dep = manifest["dependencies"].get("libp2p") or manifest["target"]['cfg(not(target_arch = "wasm32"))']["dependencies"]["libp2p"]
            self.assertEqual((dep["git"], dep["rev"]), (URL, REVISION))
            self.assertFalse(dep["default-features"])
            self.assertTrue(dep["optional"])
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        for name in ("libp2p", "libp2p-core", "libp2p-rendezvous"):
            packages = [p for p in lock["package"] if p["name"] == name]
            self.assertEqual(len(packages), 1)
            self.assertEqual(packages[0]["source"], f"git+{URL}?rev={REVISION}#{REVISION}")
        root = tomllib.loads((ROOT / "Cargo.toml").read_text())
        self.assertNotIn("libp2p-rendezvous", root["patch"][URL])
        self.assertNotIn("libp2p-swarm", root["patch"][URL])
        self.assertEqual(list(ROOT.glob("vendor-*")), [])
        expected_vendor = {"actions-cache-explicit-context", "eventsource-stream-0.2.3", "if-watch-3.2.2", "libp2p-quic-0.15.0", "snow-0.10.0"}
        rustls = ROOT / "vendor/rustls-0.23.46"
        if rustls.is_dir():
            expected_vendor.add(rustls.name)
            vendor = tomllib.loads((rustls / "Cargo.toml").read_text())
            self.assertEqual((vendor["package"]["name"], vendor["package"]["version"]), ("rustls", "0.23.46"))
            world_service = tomllib.loads((ROOT / "crates/oasis7_world_service_orthogonal_blob/Cargo.toml").read_text())
            self.assertEqual(world_service["target"]['cfg(target_os = "linux")']["dependencies"]["bounded_rustls"], {
                "package": "rustls", "path": "../../vendor/rustls-0.23.46",
                "default-features": False, "features": ["std", "ring"],
            })
            self.assertIn("vendor/rustls-0.23.46", root["workspace"]["exclude"])
            self.assertFalse(any("rustls" in patches for patches in root["patch"].values()))
            rustls_lock = [pkg for pkg in lock["package"] if pkg["name"] == "rustls" and pkg["version"] == "0.23.46"]
            self.assertEqual(
                [pkg.get("source", "") for pkg in rustls_lock],
                ["", "registry+https://github.com/rust-lang/crates.io-index"],
            )
        h2 = ROOT / "vendor/h2-0.4.15"
        if h2.is_dir():
            expected_vendor.add(h2.name)
            vendor = tomllib.loads((h2 / "Cargo.toml").read_text())
            self.assertEqual((vendor["package"]["name"], vendor["package"]["version"]), ("h2", "0.4.15"))
            world_service = tomllib.loads((ROOT / "crates/oasis7_world_service_orthogonal_blob/Cargo.toml").read_text())
            self.assertEqual(world_service["target"]['cfg(target_os = "linux")']["dependencies"]["bounded_h2"], {
                "package": "h2", "path": "../../vendor/h2-0.4.15", "default-features": False,
            })
            self.assertIn("vendor/h2-0.4.15", root["workspace"]["exclude"])
            self.assertFalse(any("h2" in patches for patches in root["patch"].values()))
            path_packages = [pkg for pkg in lock["package"] if pkg["name"] == "h2" and "source" not in pkg]
            self.assertEqual([pkg["version"] for pkg in path_packages], ["0.4.15"])
        ring = ROOT / "vendor/ring-0.17.14"
        if ring.is_dir():
            expected_vendor.add(ring.name)
            manifest = tomllib.loads((ring / "Cargo.toml").read_text())
            self.assertIn((manifest["package"]["name"], manifest["package"]["version"],
                           manifest["package"]["links"]), {
                ("ring", "0.17.14", "ring_core_0_17_14_"),
                ("oasis7_ring_rsa", "0.17.14", "oasis7_ring_rsa_core_0_17_14_"),
            })
            self.assertEqual(manifest["lib"]["name"], "ring")
            self.assertFalse(any(pkg["name"] == "oasis7_ring_rsa" for pkg in lock["package"]))
            self.assertIn("vendor/ring-0.17.14", root["workspace"]["exclude"])
            self.assertFalse(any({"ring", "oasis7_ring_rsa"} & patches.keys()
                                 for patches in root["patch"].values()))
            ring_lock = [pkg for pkg in lock["package"] if pkg["name"] == "ring" and pkg["version"] == "0.17.14"]
            self.assertEqual(len(ring_lock), 1)
            self.assertEqual(ring_lock[0]["source"], "registry+https://github.com/rust-lang/crates.io-index")
            pin = json.loads((ROOT / "scripts/ci-ring-0.17.14-originals.json").read_text())
            self.assertEqual(ring_lock[0]["checksum"], pin["crate_archive_sha256"])
        self.assertEqual({p.name for p in (ROOT / "vendor").iterdir() if p.is_dir()}, expected_vendor)
        timers = [p for p in lock["package"] if p["name"] == "futures-timer"]
        self.assertTrue(all(tuple(map(int, p["version"].split("."))) >= (3, 0, 4) for p in timers))

    def test_wasm_builder_is_isolated_from_root_workspace_path_patches(self):
        # The WASM builder uses its own standalone workspace under docker/wasm-builder/.
        root = tomllib.loads((ROOT / "Cargo.toml").read_text())
        docker = (ROOT / "docker/wasm-builder/Dockerfile").read_text().splitlines()
        context_policy = (ROOT / ".dockerignore").read_text().splitlines()
        self.assertNotIn("COPY --chmod=0755 Cargo.toml Cargo.lock /opt/oasis7/", docker)
        self.assertNotIn("!Cargo.toml", context_policy)
        self.assertNotIn("!Cargo.lock", context_policy)
        paths = [root["patch"][URL][name]["path"]
                 for name in ("libp2p-quic",)]
        paths.append(root["patch"]["crates-io"]["if-watch"]["path"])
        for patch in paths:
            self.assertTrue((ROOT / patch / "Cargo.toml").is_file())
            self.assertNotIn(f"COPY --chmod=0755 {patch} /opt/oasis7/{patch}", docker)
            self.assertNotIn(f"!{patch}/", context_policy)
            self.assertNotIn(f"!{patch}/Cargo.toml", context_policy)

    def test_snow_patch_preserves_crypto_and_removes_vulnerable_curve_graph(self):
        vendor = ROOT / "vendor/snow-0.10.0"
        provenance = json.loads((vendor / "upstream-source-sha256.json").read_text())
        self.assertEqual(provenance["crate_archive_sha256"],
                         "599b506ccc4aff8cf7844bc42cf783009a434c1e26c964432560fb6d6ad02d82")
        for name, expected in provenance["unchanged_files_sha256"].items():
            self.assertEqual(hashlib.sha256((vendor / name).read_bytes()).hexdigest(), expected, name)
        self.assertEqual(
            {str(p.relative_to(vendor)) for p in (vendor / "src").rglob("*.rs")},
            {name for name in provenance["unchanged_files_sha256"] if name.startswith("src/")},
        )
        manifest = tomllib.loads((vendor / "Cargo.toml").read_text())
        self.assertEqual(manifest["dependencies"]["curve25519-dalek"]["version"], "5.1.0")
        self.assertFalse(manifest["dependencies"]["curve25519-dalek"]["default-features"])
        self.assertEqual(manifest["dev-dependencies"]["x25519-dalek"]["version"], "3")
        root = tomllib.loads((ROOT / "Cargo.toml").read_text())
        self.assertEqual(root["patch"]["crates-io"]["snow"]["path"], "vendor/snow-0.10.0")
        for lockfile in (ROOT / "Cargo.lock", vendor / "Cargo.lock",
                         ROOT / "vendor/libp2p-quic-0.15.0/Cargo.lock",
                         ROOT / "tools/oasis7-command-center/Cargo.lock"):
            packages = tomllib.loads(lockfile.read_text())["package"]
            curves = [p for p in packages if p["name"] == "curve25519-dalek"]
            self.assertEqual([p["version"] for p in curves], ["5.1.0"], str(lockfile))
        packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
        snow = [p for p in packages if p["name"] == "snow"]
        self.assertEqual(len(snow), 1)
        self.assertNotIn("source", snow[0])

    def test_if_watch_patch_preserves_sources_and_removes_paste(self):
        vendor = ROOT / "vendor/if-watch-3.2.2"
        provenance = json.loads((vendor / "upstream-source-sha256.json").read_text())
        actual = {str(p.relative_to(vendor)): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in (vendor / "src").rglob("*.rs")}
        self.assertEqual(actual, provenance["unchanged_source_sha256"])
        self.assertEqual(provenance["crate_archive_sha256"],
                         "71c02a5161c313f0cbdbadc511611893584a10a7b6153cb554bdf83ddce99ec2")
        manifest = tomllib.loads((vendor / "Cargo.toml").read_text())
        deps = manifest["target"]['cfg(target_os = "linux")']["dependencies"]
        expected = {"netlink-sys": "0.9.0", "netlink-packet-core": "0.9.0",
                    "netlink-packet-route": "0.33.0", "netlink-proto": "0.13.0",
                    "rtnetlink": "0.23.0"}
        for name, version in expected.items():
            self.assertEqual(deps[name]["version"], version)
            self.assertFalse(deps[name]["default-features"])
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
        watchers = [p for p in lock if p["name"] == "if-watch"]
        self.assertEqual(len(watchers), 1)
        self.assertNotIn("source", watchers[0])
        self.assertFalse(any(p["name"] == "paste" for p in lock))
        core = [p for p in lock if p["name"] == "netlink-packet-core"]
        self.assertEqual([p["version"] for p in core], ["0.9.0"])

    def test_quic_patch_provenance_and_minimal_surface(self):
        vendor = ROOT / "vendor/libp2p-quic-0.15.0"
        upstream = json.loads((vendor / "upstream-source-sha256.json").read_text())
        patched = json.loads((vendor / "local-patch-sha256.json").read_text())
        self.assertTrue(set(upstream).isdisjoint(patched))
        self.assertEqual(set(patched), {"src/connection/connecting.rs", "src/transport.rs"})
        actual = {str(p.relative_to(vendor)): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in (vendor / "src").rglob("*.rs")}
        self.assertEqual(actual, upstream | patched)
        manifest = tomllib.loads((vendor / "Cargo.toml").read_text())
        self.assertIn("workspace", manifest)
        self.assertEqual(manifest["patch"]["crates-io"]["if-watch"]["path"], "../if-watch-3.2.2")
        self.assertEqual(manifest["package"]["version"], "0.15.0")
        self.assertEqual(manifest["package"]["metadata"]["oasis7-compat"]["upstream-revision"], REVISION)
        for dep_name in ("libp2p-core", "libp2p-tls"):
            dep = manifest["dependencies"][dep_name]
            self.assertEqual((dep["git"], dep["rev"]), (URL, REVISION))
        packages = tomllib.loads((vendor / "Cargo.lock").read_text())["package"]
        self.assertFalse(any(p["name"] == "paste" for p in packages))
        watchers = [p for p in packages if p["name"] == "if-watch"]
        self.assertEqual(len(watchers), 1)
        self.assertNotIn("source", watchers[0])

    def test_eventsource_stream_patch_provenance_and_bom_fix(self):
        vendor = ROOT / "vendor/eventsource-stream-0.2.3"
        provenance = json.loads((vendor / "upstream-source-sha256.json").read_text())
        patched = json.loads((vendor / "local-patch-sha256.json").read_text())
        self.assertEqual(
            provenance["crate_archive_sha256"],
            "74fef4569247a5f429d9156b9d0a2599914385dd189c539334c625d8099d90ab",
        )
        self.assertEqual(set(patched), {"src/event_stream.rs"})
        self.assertTrue(set(provenance["unchanged_files_sha256"]).isdisjoint(patched))
        actual = {
            str(p.relative_to(vendor)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in (vendor / "src").rglob("*.rs")
        }
        self.assertEqual(actual, provenance["unchanged_files_sha256"] | patched)
        event_stream_rs = (vendor / "src/event_stream.rs").read_text(encoding="utf-8")
        self.assertNotIn("&string[1..]", event_stream_rs)
        self.assertIn("&string['\\u{feff}'.len_utf8()..]", event_stream_rs)
        root = tomllib.loads((ROOT / "Cargo.toml").read_text())
        self.assertIn("vendor/eventsource-stream-0.2.3", root["workspace"]["exclude"])
        self.assertEqual(
            root["patch"]["crates-io"]["eventsource-stream"]["path"],
            "vendor/eventsource-stream-0.2.3",
        )
        packages = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
        es_pkgs = [p for p in packages if p["name"] == "eventsource-stream"]
        self.assertEqual(len(es_pkgs), 1)
        self.assertNotIn("source", es_pkgs[0])


if __name__ == "__main__":
    unittest.main()
