#!/usr/bin/env bash
# Fill the winget manifest templates for one release.
#   packaging/winget/fill.sh VERSION URL SHA256 DATE OUTDIR
# Writes OUTDIR/manifests/e/evulnet/rustdeck/VERSION/*.yaml, the layout
# microsoft/winget-pkgs expects. Validate on Windows with:
#   winget validate --manifest OUTDIR/manifests/e/evulnet/rustdeck/VERSION
set -euo pipefail
[ $# -eq 5 ] || { sed -n '2,6p' "$0"; exit 2; }
version=$1 url=$2 sha=$3 date=$4 out=$5
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || { echo "bad version: $version" >&2; exit 2; }
[[ $sha =~ ^[0-9A-Fa-f]{64}$ ]] || { echo "bad sha256: $sha" >&2; exit 2; }
[[ $url =~ ^https://[^[:space:]]+\.exe$ ]] || { echo "bad url: $url" >&2; exit 2; }
[[ $date =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || { echo "bad date: $date" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
dest="$out/manifests/e/evulnet/rustdeck/$version"
mkdir -p "$dest"
for f in "$here"/*.yaml; do
  sed -e "s|{{VERSION}}|$version|g" -e "s|{{URL}}|$url|g" \
      -e "s|{{SHA}}|${sha^^}|g" -e "s|{{DATE}}|$date|g" "$f" > "$dest/$(basename "$f")"
done
if grep -l '{{' "$dest"/*.yaml; then echo "unfilled placeholder" >&2; exit 1; fi
echo "$dest"
