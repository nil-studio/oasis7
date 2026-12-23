#!/usr/bin/env bash
# Shared Release/Mainnet Web dist builder staged from trusted workflow SHA.
# The selected business checkout and artifact identities remain unchanged.
set -euo pipefail
if (( $# != 1 )); then
  echo 'usage: package-build-web-dists.sh release|mainnet' >&2
  exit 2
fi
case "$1" in
  release) output_dir=output/release ;;
  mainnet) output_dir=output/mainnet-packages ;;
  *) echo 'invalid Web dist build profile' >&2; exit 2 ;;
esac
mkdir -p "$output_dir/web-dist" "$output_dir/viewer-optional-payload"
./scripts/build-viewer-software-safe.sh --optional-payload-dir "$output_dir/viewer-optional-payload"
./scripts/copy-viewer-web-dist.sh \
  --dist-dir "$output_dir/web-dist" \
  --optional-payload-dir "$output_dir/viewer-optional-payload"
./scripts/package-viewer-web-delivery.sh \
  --web-dist "$output_dir/web-dist" \
  --optional-payload-dir "$output_dir/viewer-optional-payload" \
  --out-file "$output_dir/oasis7-viewer-web-delivery.tar.gz"
