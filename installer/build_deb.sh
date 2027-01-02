#!/usr/bin/env bash
set -euo pipefail

SKIP_BUILD=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

if [ "$SKIP_BUILD" -eq 0 ]; then
  echo "=== 1. Building Mayon Compiler & MVM (release) ==="
  cargo build --release -p mayon-driver -p mayon-mvm -p mayon-rt --features mayon-driver/proprietary
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
VERSION="${VERSION:-0.3.0}"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"

PKG_NAME="mayon_${VERSION}_${ARCH}"
STAGE_DIR="$REPO_ROOT/target/deb_stage/$PKG_NAME"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR/DEBIAN" "$STAGE_DIR/usr/local/bin"

MAYON_BIN="$REPO_ROOT/target/release/mayon"
MVM_BIN="$REPO_ROOT/target/release/mvm"
if [ ! -f "$MAYON_BIN" ]; then
  echo "Missing $MAYON_BIN" >&2
  exit 1
fi
if [ ! -f "$MVM_BIN" ]; then
  echo "Missing $MVM_BIN" >&2
  exit 1
fi

install -m 0755 "$MAYON_BIN" "$STAGE_DIR/usr/local/bin/mayon"
install -m 0755 "$MVM_BIN" "$STAGE_DIR/usr/local/bin/mvm"

if [ -f "$REPO_ROOT/target/release/libmayon_rt.a" ]; then
  install -m 0644 "$REPO_ROOT/target/release/libmayon_rt.a" "$STAGE_DIR/usr/local/bin/libmayon_rt.a"
fi

RLIB_SRC=""
if [ -f "$REPO_ROOT/target/release/libmayon_rt.rlib" ]; then
  RLIB_SRC="$REPO_ROOT/target/release/libmayon_rt.rlib"
else
  RLIB_SRC="$(ls -t "$REPO_ROOT"/target/release/deps/libmayon_rt*.rlib 2>/dev/null | head -n 1 || true)"
fi
if [ -n "$RLIB_SRC" ] && [ -f "$RLIB_SRC" ]; then
  install -m 0644 "$RLIB_SRC" "$STAGE_DIR/usr/local/bin/libmayon_rt.rlib"
fi

mkdir -p "$STAGE_DIR/usr/share/doc/mayon"
install -m 0644 "$REPO_ROOT/LICENSE" "$STAGE_DIR/usr/share/doc/mayon/LICENSE"
install -m 0644 "$REPO_ROOT/crates/mayon-migrate/LICENSE" "$STAGE_DIR/usr/share/doc/mayon/LICENSE-mayon-migrate.txt"
install -m 0644 "$REPO_ROOT/crates/mayon-mvm/LICENSE" "$STAGE_DIR/usr/share/doc/mayon/LICENSE-mayon-mvm.txt"
install -m 0644 "$REPO_ROOT/REGISTRY_TOS.md" "$STAGE_DIR/usr/share/doc/mayon/REGISTRY_TOS.md"
install -m 0644 "$REPO_ROOT/THIRD_PARTY_NOTICES.md" "$STAGE_DIR/usr/share/doc/mayon/THIRD_PARTY_NOTICES.md"

cat > "$STAGE_DIR/DEBIAN/control" <<EOF
Package: mayon
Version: $VERSION
Section: devel
Priority: optional
Architecture: $ARCH
Maintainer: BALAVIGNESH M
Description: Mayon Compiler & MVM Portable Runtime
EOF

DEB_OUT="$REPO_ROOT/target/${PKG_NAME}.deb"
echo "=== 2. Building .deb Package ==="
if dpkg-deb --help 2>&1 | grep -q -- '--root-owner-group'; then
  dpkg-deb --build --root-owner-group "$STAGE_DIR" "$DEB_OUT"
else
  dpkg-deb --build "$STAGE_DIR" "$DEB_OUT"
fi

echo "=== .deb Built Successfully: $DEB_OUT ==="
