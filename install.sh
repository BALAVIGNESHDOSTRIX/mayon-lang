#!/usr/bin/env bash
set -euo pipefail

echo "=== Building Mayon Compiler (release) ==="
cargo build --release -p mayon-driver

INSTALL_DIR="$HOME/.mayon/bin"
mkdir -p "$INSTALL_DIR"

cp target/release/mayon "$INSTALL_DIR/mayon"

RLIB_PATH="$(ls -t target/release/deps/libmayon_rt*.rlib target/release/build/mayon-rt/*/out/libmayon_rt*.rlib 2>/dev/null | head -n 1 || true)"
if [ -z "$RLIB_PATH" ]; then
  echo "error: could not locate libmayon_rt*.rlib in target/release" >&2
  exit 1
fi
cp "$RLIB_PATH" "$INSTALL_DIR/libmayon_rt.rlib"

echo ""
echo "=== Mayon installed to $INSTALL_DIR ==="
echo "Add to your shell profile (~/.bashrc or ~/.zshrc):"
echo "  export PATH=\"\$HOME/.mayon/bin:\$PATH\""
echo "Then run: mayon helloworld.myn"
