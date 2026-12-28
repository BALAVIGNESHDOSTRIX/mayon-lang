#!/usr/bin/env bash
set -euo pipefail

VERSION="${MAYON_VERSION:-v0.2.0}"
FROM_SOURCE=0
for arg in "$@"; do
  if [ "$arg" = "--from-source" ]; then
    FROM_SOURCE=1
  fi
done

INSTALL_DIR="$HOME/.mayon/bin"
mkdir -p "$INSTALL_DIR"

if [ "$FROM_SOURCE" -eq 1 ] || [ -f "Cargo.toml" ]; then
  echo "=== Building Mayon Compiler & MVM from source (release) ==="
  cargo build --release -p mayon-driver -p mayon-mvm -p mayon-rt
  cp target/release/mayon "$INSTALL_DIR/mayon"
  cp target/release/mvm "$INSTALL_DIR/mvm"

  if [ -f "target/release/libmayon_rt.a" ]; then
    cp target/release/libmayon_rt.a "$INSTALL_DIR/libmayon_rt.a"
  fi

  RLIB_PATH="$(ls -t target/release/deps/libmayon_rt*.rlib target/release/build/mayon-rt/*/out/libmayon_rt*.rlib 2>/dev/null | head -n 1 || true)"
  if [ -n "$RLIB_PATH" ]; then
    cp "$RLIB_PATH" "$INSTALL_DIR/libmayon_rt.rlib"
  fi
else
  OS="$(uname -s)"
  ARCH="$(uname -m)"
  case "$OS-$ARCH" in
    Linux-x86_64)  ASSET="mayon-linux-x86_64"; MVM_ASSET="mvm-linux-x86_64" ;;
    Darwin-arm64)  ASSET="mayon-macos-arm64"; MVM_ASSET="mvm-macos-arm64" ;;
    *)
      echo "error: unsupported platform '$OS-$ARCH' for prebuilt binary; clone repo and run ./install.sh --from-source" >&2
      exit 1
      ;;
  esac
  BASE_URL="https://github.com/BALAVIGNESHDOSTRIX/mayon-lang/releases/download/$VERSION"
  echo "=== Downloading standalone Mayon $VERSION ($ASSET, no Rust required) ==="
  curl -fsSL "$BASE_URL/$ASSET" -o "$INSTALL_DIR/mayon"
  chmod +x "$INSTALL_DIR/mayon"
  if curl -fsSL "$BASE_URL/$MVM_ASSET" -o "$INSTALL_DIR/mvm"; then
    chmod +x "$INSTALL_DIR/mvm"
  else
    rm -f "$INSTALL_DIR/mvm"
  fi
  curl -fsSL "$BASE_URL/libmayon_rt.a" -o "$INSTALL_DIR/libmayon_rt.a" || true
fi

echo ""
echo "=== Mayon installed to $INSTALL_DIR ==="
echo "Add to your shell profile (~/.bashrc or ~/.zshrc):"
echo "  export PATH=\"\$HOME/.mayon/bin:\$PATH\""
echo "Then run: mayon helloworld.myn"
