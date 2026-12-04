#!/usr/bin/env bash
# Regenerates the translation template from the .slint sources and fails if
# the committed one differs (a string was added, changed or removed without
# updating crates/app/i18n/edict-app.pot).
#
#   tools/i18n-check.sh          check
#   tools/i18n-check.sh --write  update the committed template
set -euo pipefail
cd "$(dirname "$0")/.."
pot=crates/app/i18n/edict-app.pot
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
slint-tr-extractor --package-name edict-app -o "$tmp" crates/app/ui/*.slint
# Compare messages only: the header has a timestamp, and source line
# references move with every unrelated edit.
strip() { sed -e '/^"POT-Creation-Date/d' -e '/^#:/d' "$1"; }
if [[ "${1:-}" == "--write" ]]; then
  cp "$tmp" "$pot"
  echo "updated $pot"
elif ! diff -u <(strip "$pot") <(strip "$tmp"); then
  echo "translation template is out of date: run tools/i18n-check.sh --write" >&2
  exit 1
fi
