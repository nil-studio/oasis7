#!/usr/bin/env python3
"""Trusted common native packaging matrix for Release and Mainnet.

This tool only describes the historical three existing artifact platforms.
It does not grant publish rights, write caches, or change source qualification.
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


def matrix(profile):
    if profile not in ("release", "mainnet"):
        raise ValueError("unsupported native packaging profile")
    return {"include": [dict(platform) for platform in PLATFORMS]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("release", "mainnet"), required=True)
    parser.add_argument("--github-output", type=Path)
    args = parser.parse_args()
    result = json.dumps(matrix(args.profile), separators=(",", ":"))
    if args.github_output is None:
        print(result)
    else:
        with args.github_output.open("a", encoding="utf-8") as stream:
            stream.write("matrix=" + result + "\n")


if __name__ == "__main__":
    main()
