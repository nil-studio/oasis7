#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VIEWER_DIR="$ROOT_DIR/crates/oasis7_viewer"
DIST_DIR="$VIEWER_DIR/dist"
ADDRESS="127.0.0.1"
PORT="4173"
CANONICAL_ONLY=0

usage() {
  cat <<'USAGE'
Usage: ./scripts/run-viewer-web.sh [options]

Build and serve the viewer static site.

Options:
  --address <host>  HTTP bind address (default: 127.0.0.1)
  --port <port>     HTTP bind port (default: 4173)
  --canonical-only  explicit canonical Viewer routes only (no legacy aliases)
  -h, --help        Show this help
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --address)
      ADDRESS="${2:-}"
      shift 2
      ;;
    --port)
      PORT="${2:-}"
      shift 2
      ;;
    --canonical-only)
      [[ "$CANONICAL_ONLY" == 0 ]] || { echo "error: duplicate --canonical-only" >&2; exit 2; }
      CANONICAL_ONLY=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[[ -n "$ADDRESS" ]] || { echo "error: --address cannot be empty" >&2; exit 2; }
[[ "$PORT" =~ ^[0-9]+$ ]] || { echo "error: --port must be a positive integer" >&2; exit 2; }

if ! command -v npm >/dev/null 2>&1; then
  echo "error: npm is not installed" >&2
  exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "error: python3 is not installed" >&2
  exit 1
fi

viewer_mode_args=()
if [[ "$CANONICAL_ONLY" == 1 ]]; then
  viewer_mode_args+=(--canonical-only)
fi
(
  cd "$ROOT_DIR"
  ./scripts/build-viewer-software-safe.sh "${viewer_mode_args[@]}" >/dev/null
)
mkdir -p "$DIST_DIR"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --dist-dir "$DIST_DIR" "${viewer_mode_args[@]}"

exec python3 -m http.server "$PORT" --bind "$ADDRESS" --directory "$DIST_DIR"
