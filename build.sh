#!/usr/bin/env bash
# Build the wasm package and place it into www/pkg, so that the www/
# directory becomes a self-contained, ready-to-deploy static application.
#
# Usage: ./build.sh [--dev]
#   --dev  build without optimizations (faster compile, bigger .wasm)
set -euo pipefail
cd "$(dirname "$0")"

PROFILE=--release
if [[ "${1:-}" == "--dev" ]]; then
    PROFILE=--dev
fi

if ! command -v wasm-pack >/dev/null 2>&1; then
    echo "wasm-pack not found. Install it with: cargo install wasm-pack" >&2
    exit 1
fi

if ! rustup target list --installed 2>/dev/null | grep -q '^wasm32-unknown-unknown$'; then
    echo "Adding wasm32-unknown-unknown target..."
    rustup target add wasm32-unknown-unknown
fi

wasm-pack build "$PROFILE" --target web --out-dir www/pkg

# wasm-pack drops a .gitignore ignoring the whole pkg dir; remove it so the
# build output can be committed/deployed as part of www/ if desired.
rm -f www/pkg/.gitignore

echo
echo "Done. Deployable app is in ./www — serve it with any static HTTP server, e.g.:"
echo "  cd www && python3 -m http.server 8000"
