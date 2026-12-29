#!/bin/sh
# Exercise the release gates using fixtures, without creating a tag.
set -eu
cd "$(dirname "$0")/.."
# Also check the actual release candidate, before the tag is created.
sh tools/release-notes.sh "v$(sh tools/release-version.sh)" >/dev/null
version=$(sh tools/release-version.sh)
case "$version" in
  *-dev.*) ;; # Development builds are not advertised.
  *)
    python3 - "$version" <<'PY'
from pathlib import Path
import re
import sys

version = sys.argv[1]
site = Path('site/index.html').read_text()
base = 'https://github.com/froziiik/Oxel/releases'
files = ['SHA256SUMS', f'Oxel-{version}.dmg', f'Oxel-{version}-windows-x64.exe',
         f'oxel_{version}_amd64.deb', f'Oxel-{version}-x86_64.AppImage']
expected = [f'{base}/tag/v{version}'] * 2 + [f'{base}/download/v{version}/{f}' for f in files]
links = re.findall(r'href="([^"]+/releases/(?:tag|download)/[^"]+)"', site)
if f'**[{version}]({base}/tag/v{version})**' not in Path('README.md').read_text():
    sys.exit(f'Update the release announcement in README.md for v{version}')
if sorted(links) != sorted(expected) or f'>v{version} ' not in site or f' {version} requires Git' not in site:
    sys.exit(f'Update site/index.html for v{version} including badge, text, notes, checksums and packages')
PY
    ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/tools"
cp tools/release-version.sh tools/release-notes.sh "$tmp/tools/"
cd "$tmp"
printf '%s\n' '[workspace.package]' 'version = "0.1.0-rc.1"' '[workspace.dependencies]' > Cargo.toml
printf '%s\n' '## 0.1.0-rc.1' 'Preview' '## 0.0.1' 'Earlier' > CHANGELOG.md
test "$(sh tools/release-version.sh --deb)" = '0.1.0~rc.1'
test "$(sh tools/release-notes.sh v0.1.0-rc.1)" = Preview
if sh tools/release-notes.sh v0.1.0 2>/dev/null; then exit 1; fi
printf '%s\n' '## 0.1.0-rc.1' '' '## 0.0.1' 'Earlier' > CHANGELOG.md
if sh tools/release-notes.sh v0.1.0-rc.1 >/dev/null; then exit 1; fi
printf '%s\n' '[workspace.package]' 'version = "0.1.0"' > Cargo.toml
test "$(sh tools/release-version.sh --deb)" = '0.1.0'
printf '%s\n' '## 0.1.0' 'First' '## 0.1.0' 'Duplicate' > CHANGELOG.md
if sh tools/release-notes.sh v0.1.0 >/dev/null; then exit 1; fi
printf '%s\n' '[package]' 'version = "1.0.0"' > Cargo.toml
if sh tools/release-version.sh 2>/dev/null; then exit 1; fi
for invalid in 0.2.0-beta.2 0.2.0-dev1 0.2.0-rc 0.2.0-dev.0 0.2.0-rc.01 01.2.0 1.2 1.2.3-dev.1.2; do
  printf '[workspace.package]\nversion = "%s"\n' "$invalid" > Cargo.toml
  if sh tools/release-version.sh 2>/dev/null; then exit 1; fi
done
printf '%s\n' '[workspace.package]' 'version = "0.2.0-dev.10"' > Cargo.toml
test "$(sh tools/release-version.sh --deb)" = '0.2.0~dev.10'
