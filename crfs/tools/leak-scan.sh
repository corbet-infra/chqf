#!/bin/sh
# SPDX-License-Identifier: LGPL-3.0-or-later
# Run before every push of this public repository: nothing private may be in it.
#   tools/leak-scan.sh PATTERNS_FILE
#
# Usage: tools/leak-scan.sh PATTERNS_FILE
#
# Pattern file syntax (<kind> <regex> per line, kept outside the repository):
#   Each non-blank, non-comment line has the form: <kind> <regex>
#   where <kind> is an identifier and <regex> is an extended regular expression.
#   The patterns file is kept outside this repository and passed as the first argument.
#
# Published release reference:
#   https://forge.corbet.ch/corbet-forge/cidx/releases/download/leakscan-v0.1.0/leak-scan-v0.1.0-x86_64-unknown-linux-musl
#   SHA-256 dbb045ecc02de2756d988eef45cf8539c3b568f1fddfb6f2552967b219674225
#
# Exit codes: 0 clean, 1 findings, 2 usage or configuration error
set -eu

if [ -z "${1:-}" ]; then
  echo "usage: tools/leak-scan.sh PATTERNS_FILE" >&2
  exit 2
fi

# Resolve a relative patterns path before cd, so callers invoking
# cswd/tools/leak-scan.sh ../patterns.txt from the repository root work.
case "$1" in
  /*) patterns="$1" ;;
  *) patterns="$PWD/$1" ;;
esac

if [ -n "${LEAK_SCAN_BIN:-}" ] && [ -x "$LEAK_SCAN_BIN" ]; then
  BIN="$LEAK_SCAN_BIN"
elif command -v leak-scan >/dev/null 2>&1; then
  BIN="$(command -v leak-scan)"
else
  echo "LEAK-SCAN: leak-scan binary not found (set LEAK_SCAN_BIN or put leak-scan from corbet-forge/cidx leakscan-v0.1.0 on PATH)" >&2
  exit 2
fi

# Make a relative binary path absolute before cd as well.
case "$BIN" in
  /*) ;;
  *) BIN="$PWD/$BIN" ;;
esac

cd "$(dirname "$0")/.."

exec "$BIN" --patterns "$patterns" .
