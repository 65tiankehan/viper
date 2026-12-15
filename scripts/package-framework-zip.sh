#!/usr/bin/env bash
# package-framework-zip.sh <version> <dist-dir> [out-dir]
#
# Builds viper-framework-<version>-install.zip and viper-framework.zip (containing ONLY
# install.bat, uninstall.bat and README.txt — zero executables/DLLs inside the zip so browsers
# and AV never flag it) plus framework-manifest.json with the SHA-256 of every framework DLL
# (consumed by viper-mod-manager releases and install.bat).
set -euo pipefail
VERSION="${1:-}"; DIST="${2:-dist}"; OUT="${3:-dist}"
[ -n "$VERSION" ] && [ -d "$DIST" ] || { echo "usage: package-framework-zip.sh <version> <dist-dir> [out-dir]" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"

sha_of() {
  local f="$DIST/$1"
  [ -f "$f" ] || { echo "package-framework-zip: missing $f" >&2; exit 1; }
  shasum -a 256 "$f" | cut -c1-64
}
size_of() {
  wc -c < "$DIST/$1" | tr -d ' '
}

SHA_CORE="$(sha_of viper_core.dll)"
SHA_ASI="$(sha_of viper_asi.dll)"
SHA_PROXY="$(sha_of xinput1_4.dll)"
SHA_VERSION="$(sha_of version.dll)"
SHA_HOTLOAD="$(sha_of viper_hotload.dll)"
SHA_TRAINER="$(sha_of viper_trainer.dll)"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

for f in install.bat uninstall.bat README.txt; do
  sed \
    -e "s/@VERSION@/$VERSION/g" \
    -e "s/@TAG@/v$VERSION/g" \
    -e "s/@SHA256_CORE@/$SHA_CORE/g" \
    -e "s/@SHA256_ASI@/$SHA_ASI/g" \
    -e "s/@SHA256_PROXY@/$SHA_PROXY/g" \
    -e "s/@SHA256_VERSION@/$SHA_VERSION/g" \
    -e "s/@SHA256_HOTLOAD@/$SHA_HOTLOAD/g" \
    -e "s/@SHA256_TRAINER@/$SHA_TRAINER/g" \
    "$ROOT/packaging/framework/$f" |
    sed -e 's/\r$//' -e 's/$/\r/' > "$STAGE/$f"
  if grep -q '@[A-Z0-9_]*@' "$STAGE/$f"; then
    echo "package-framework-zip: unfilled placeholder in $f" >&2
    exit 1
  fi
  if LC_ALL=C grep -q '[^[:print:][:space:]]' "$STAGE/$f"; then
    echo "package-framework-zip: $f must be ASCII" >&2
    exit 1
  fi
done

mkdir -p "$OUT"
OUT_ABS="$(cd "$OUT" && pwd -P)"
ZIP_VER="$OUT_ABS/viper-framework-$VERSION-install.zip"
ZIP_LATEST="$OUT_ABS/viper-framework.zip"
rm -f "$ZIP_VER" "$ZIP_LATEST"
(cd "$STAGE" && TZ=UTC touch -t 202601010000 install.bat uninstall.bat README.txt && zip -q -X -9 "$ZIP_VER" install.bat uninstall.bat README.txt)
cp "$ZIP_VER" "$ZIP_LATEST"

# Write framework-manifest.json for downstream consumers (viper-mod-manager, CI, third-party tools).
MANIFEST="$OUT_ABS/framework-manifest.json"
{
  echo "{"
  echo "  \"version\": \"$VERSION\","
  echo "  \"tag\": \"v$VERSION\","
  echo "  \"abi\": 2,"
  echo "  \"ipc_version\": 1,"
  echo "  \"status_version\": 1,"
  echo "  \"files\": {"
  FIRST=1
  for dll in viper_core.dll viper_asi.dll xinput1_4.dll version.dll viper_hotload.dll viper_trainer.dll viper_kbm.dll; do
    if [ -f "$DIST/$dll" ]; then
      if [ "$FIRST" -eq 0 ]; then echo ","; fi
      FIRST=0
      printf '    "%s": { "sha256": "%s", "size": %s }' "$dll" "$(sha_of "$dll")" "$(size_of "$dll")"
    fi
  done
  echo ""
  echo "  }"
  echo "}"
} > "$MANIFEST"

echo "packaged: $ZIP_VER"
echo "packaged: $ZIP_LATEST"
echo "manifest: $MANIFEST"
