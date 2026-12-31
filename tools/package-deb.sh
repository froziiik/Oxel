#!/bin/sh
# Run on x86_64 Linux after cargo build --release -p oxel.
set -eu
cd "$(dirname "$0")/.."
deb_version=$(sh tools/release-version.sh --deb)
test "$(dpkg --print-architecture)" = amd64
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
install -Dm755 target/release/oxel "$stage/usr/bin/oxel"
strip --strip-unneeded "$stage/usr/bin/oxel"
install -Dm644 LICENSE "$stage/usr/share/doc/oxel/copyright"
mkdir -p "$stage/DEBIAN" "$stage/usr/share/applications" "$stage/usr/share/metainfo" dist
for size in 32 48 64 128 256 512; do
  mkdir -p "$stage/usr/share/icons/hicolor/${size}x${size}/apps"
  convert assets/icon.webp -resize "${size}x${size}" "$stage/usr/share/icons/hicolor/${size}x${size}/apps/oxel.png"
done
cat > "$stage/usr/share/applications/oxel.desktop" <<'DESKTOP'
[Desktop Entry]
Name=Oxel
Comment=GitHub and Git desktop client
Type=Application
Exec=oxel %u
Icon=oxel
Categories=Development;RevisionControl;
MimeType=x-scheme-handler/oxel;
StartupWMClass=dev.oxel.Oxel
Terminal=false
DESKTOP
desktop-file-validate "$stage/usr/share/applications/oxel.desktop"
cat > "$stage/usr/share/metainfo/dev.oxel.Oxel.metainfo.xml" <<'METAINFO'
<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application">
  <id>dev.oxel.Oxel</id>
  <name>Oxel</name>
  <summary>GitHub and Git desktop client</summary>
  <metadata_license>CC0-1.0</metadata_license>
  <project_license>GPL-3.0-or-later</project_license>
  <description>
    <p>Oxel is a native desktop client for GitHub and Git.</p>
  </description>
  <launchable type="desktop-id">oxel.desktop</launchable>
  <url type="homepage">https://github.com/froziiik/Oxel</url>
  <url type="bugtracker">https://github.com/froziiik/Oxel/issues</url>
  <provides>
    <binary>oxel</binary>
  </provides>
</component>
METAINFO
# Resolve linked library versions from the builder. Git and the Vulkan loader
# are runtime requirements that may not appear in the ELF dependency list.
mkdir "$stage/debian"
touch "$stage/debian/control"
deps=$(cd "$stage" && dpkg-shlibdeps -O usr/bin/oxel | sed -n 's/^shlibs:Depends=//p')
test -n "$deps"
rm -r "$stage/debian"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: oxel
Version: $deb_version
Architecture: amd64
Maintainer: Oxel contributors <froziiik@users.noreply.github.com>
Homepage: https://github.com/froziiik/Oxel
Depends: git, libvulkan1, $deps
Description: GitHub and Git desktop client
CONTROL
out="dist/oxel_${deb_version}_amd64.deb"
dpkg-deb --root-owner-group --build "$stage" "$out"
test "$(dpkg-deb --field "$out" Version)" = "$deb_version"
