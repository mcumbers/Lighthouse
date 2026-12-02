#!/usr/bin/env bash
# Builds Lighthouse's Linux packages, a .deb and an AppImage, in target/packages (or
# $LIGHTHOUSE_PACKAGES). Run it from the repo root on Ubuntu (the release workflow uses 22.04,
# so the packages run there and on anything newer); docs/building.md lists what to install
# first. With CARGO_PACKAGER_SIGN_PRIVATE_KEY (and _PASSWORD) set, the packages are signed for
# updates, as on the other platforms.
#
# cargo-packager makes both packages; this script works around three things in its AppImage:
# - its AppRun is saved without "execute" for other users, which would stop anyone but the
#   builder from running the AppImage: fetch it first, with the right permissions;
# - its tools are AppImages themselves, which need FUSE (missing in containers): extract them
#   instead (APPIMAGE_EXTRACT_AND_RUN);
# - the GTK plugin packs Ubuntu 22.04's Wayland libraries, which break WebKitGTK's graphics on
#   newer systems ("Could not create default EGL display"): remove them and make the AppImage
#   again, then sign it again.
set -euo pipefail

out="${LIGHTHOUSE_PACKAGES:-target/packages}"
# As an absolute path: cargo-packager resolves a relative --out-dir that doesn't exist yet from
# the app's crate folder, not from here.
mkdir -p "$out"
out="$(cd "$out" && pwd)"
arch="$(uname -m)"
tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"

mkdir -p "$tools"
if [ ! -f "$tools/AppRun-$arch" ]; then
  curl -fsSL -o "$tools/AppRun-$arch" \
    "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$arch"
fi
chmod 755 "$tools/AppRun-$arch"

export APPIMAGE_EXTRACT_AND_RUN=1
# An empty password is the same as none (cargo-packager refuses an empty one).
if [ -z "${CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD:-}" ]; then
  unset CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD
fi

rm -f "$out"/lighthouse_*.deb "$out"/lighthouse_*.AppImage "$out"/lighthouse_*.sig
cargo packager --release -p lighthouse-app --formats deb,appimage --out-dir "$out"

appdir="$out/.cargo-packager/appimage/lighthouse.AppDir"
appimage="$(ls "$out"/lighthouse_*.AppImage)"
rm -f "$appdir"/usr/lib/libwayland-*
OUTPUT="$appimage" PATH="$tools:$PATH" "$tools/linuxdeploy-$arch.AppImage" --appimage-extract-and-run \
  --appdir "$appdir" --exclude-library 'libwayland-*' --output appimage
if ls "$appdir"/usr/lib/libwayland-* >/dev/null 2>&1; then
  echo "The AppImage still has Wayland libraries" >&2
  exit 1
fi

if [ -n "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:-}" ]; then
  rm -f "$appimage.sig"
  cargo packager signer sign "$appimage"
fi

ls -l "$out"/lighthouse_*
