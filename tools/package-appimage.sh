#!/bin/sh
# Reuse the Debian payload so both formats ship the same stripped executable,
# desktop entry, AppStream metainfo, and hicolor icons.
set -eu
cd "$(dirname "$0")/.."
version=$(sh tools/release-version.sh)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/AppDir"
dpkg-deb -x "dist/oxel_$(sh tools/release-version.sh --deb)_amd64.deb" "$app"
cp "$app/usr/share/applications/oxel.desktop" "$app/"
cp "$app/usr/share/icons/hicolor/256x256/apps/oxel.png" "$app/"
ln -s oxel.png "$app/.DirIcon"
ln -s usr/bin/oxel "$app/AppRun"
curl --fail --location --retry 3 -o "$stage/runtime" \
  https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $stage/runtime" | sha256sum -c -
mksquashfs "$app" "$stage/payload" -all-root -noappend -comp gzip
out="dist/Oxel-$version-x86_64.AppImage"
cat "$stage/runtime" "$stage/payload" > "$out"
chmod +x "$out"
