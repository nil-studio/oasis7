#!/usr/bin/env python3
"""Trusted native platform matrices for Release, Mainnet and Testnet.

This inventory preserves each original scoped OS/target/asset set. It never
authorizes source qualification, publishing permissions or cache writes.
"""
import argparse
import json
from pathlib import Path


PLATFORMS = (
    dict(os="ubuntu-24.04", platform="linux-x64",
         asset_name="oasis7-linux-x64.deb", target_triple="native"),
    dict(os="macos-14", platform="macos-x64",
         asset_name="oasis7-macos-x64.dmg", target_triple="x86_64-apple-darwin"),
    dict(os="windows-2022", platform="windows-x64",
         asset_name="oasis7-windows-x64.exe", target_triple="native"),
)


APPLE_ARM64 = dict(os="macos-14", platform="macos-arm64",
                   asset_name="oasis7-macos-arm64.dmg",
                   target_triple="aarch64-apple-darwin")

# Preserve original Testnet scope order exactly, including Apple Silicon's
# replacement (not addition) of the macOS x64 entry.
TESTNET_SCOPES = {
    "linux_only": (PLATFORMS[0],),
    "linux_macos_x64": PLATFORMS[:2],
    "linux_macos_arm64": (PLATFORMS[0], APPLE_ARM64),
    "all_existing": PLATFORMS,
}


def matrix(profile, scope=None):
    if profile in ("release", "mainnet"):
        if scope is not None:
            raise ValueError("Release/Mainnet matrix does not accept Testnet scope")
        selected = PLATFORMS
    elif profile == "testnet":
        if scope not in TESTNET_SCOPES:
            raise ValueError("unsupported Testnet package scope")
        selected = TESTNET_SCOPES[scope]
    else:
        raise ValueError("unsupported native packaging profile")
    return {"include": [dict(platform) for platform in selected]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("release", "mainnet", "testnet"), required=True)
    parser.add_argument("--scope", help="required for Testnet; forbidden for Release/Mainnet")
    parser.add_argument("--github-output", type=Path)
    args = parser.parse_args()
    result = json.dumps(matrix(args.profile, args.scope), separators=(",", ":"))
    if args.github_output is None:
        print(result)
    else:
        with args.github_output.open("a", encoding="utf-8") as stream:
            stream.write("matrix=" + result + "\n")


if __name__ == "__main__":
    main()
