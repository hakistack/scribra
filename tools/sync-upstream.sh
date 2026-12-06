#!/usr/bin/env bash
# Vendors the Scriban test fixtures used by the compatibility suite.
#
# Usage: tools/sync-upstream.sh [path-to-existing-scriban-checkout]
#
# Without an argument the pinned tag is cloned into a temporary directory.
# The fixtures are BSD-2-Clause licensed; the upstream license and the exact
# commit are recorded next to them.
set -euo pipefail

TAG="7.6.1"
REPO="https://github.com/scriban/scriban.git"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/tests/compatibility/upstream"

if [[ $# -ge 1 ]]; then
  SRC="$(cd "$1" && pwd)"
else
  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT
  git clone --quiet --depth 1 --branch "$TAG" "$REPO" "$TMP/scriban"
  SRC="$TMP/scriban"
fi

COMMIT="$(git -C "$SRC" rev-parse HEAD)"
rm -rf "$DEST"
mkdir -p "$DEST/TestFiles" "$DEST/builtins"
cp -R "$SRC/src/Scriban.Tests/TestFiles/." "$DEST/TestFiles/"
cp "$SRC"/site/docs/builtins/*.md "$DEST/builtins/"
cp "$SRC/license.txt" "$DEST/UPSTREAM_LICENSE" 2>/dev/null || cp "$SRC/LICENSE" "$DEST/UPSTREAM_LICENSE"
cat > "$DEST/VERSION" <<VERSION
repository=$REPO
tag=$TAG
commit=$COMMIT
VERSION
cat > "$DEST/NOTICE" <<'NOTICE'
The files in this directory are copied verbatim from the Scriban project
(https://github.com/scriban/scriban), Copyright (c) Alexandre Mutel.
They are distributed under the BSD 2-Clause license reproduced in
UPSTREAM_LICENSE. They are used only as test fixtures to verify Scribra's
compatibility; Scribra does not include any Scriban source code.
NOTICE
echo "Vendored Scriban $TAG ($COMMIT) into $DEST"
