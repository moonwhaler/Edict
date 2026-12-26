#!/bin/sh
# Runs every check a release has to pass; tools/package.sh starts with it.
#
#   tools/check.sh
#
# A failed check doesn't stop the others; the end names all that failed. Checks
# whose tool isn't installed are skipped and named too:
#   cargo-deny             cargo install cargo-deny
#   slint-tr-extractor     cargo install slint-tr-extractor (and gettext)
#   shellcheck, desktop-file-validate   from the system's packages
# The tests that move files between drives use EDICT_TEST_ROOT, a folder on
# another filesystem than the temporary folder; without it one is looked for.
set -u
cd "$(dirname "$0")/.."
PATH=$PATH:$HOME/.cargo/bin
failed=
skipped=

# check NAME COMMAND...
check() {
    name=$1
    shift
    echo "== $name"
    "$@" || failed="$failed
  $name"
}

# check_with TOOL NAME COMMAND...
check_with() {
    tool=$1
    shift
    if command -v "$tool" >/dev/null; then
        check "$@"
    else
        skipped="$skipped
  $1 ($tool is not installed)"
    fi
}

mount_point() { df -P "$1" | awk 'NR == 2 { print $NF }'; }

# A writable folder on another filesystem than the temporary folder.
second_filesystem() {
    temp=$(mount_point "${TMPDIR:-/tmp}")
    for dir in /var/tmp "$HOME" /dev/shm; do
        if [ -w "$dir" ] && [ "$(mount_point "$dir")" != "$temp" ]; then
            echo "$dir"
            return
        fi
    done
}

# The version in Cargo.toml is also in the PKGBUILD and has a changelog entry.
same_version() {
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
    arch=$(sed -n 's/^pkgver=//p' packaging/arch/PKGBUILD)
    if [ "$arch" != "$version" ]; then
        echo "packaging/arch/PKGBUILD has version $arch, Cargo.toml $version" >&2
        return 1
    fi
    if ! grep -qF "## $version (" CHANGELOG.md; then
        echo "CHANGELOG.md has no entry for $version" >&2
        return 1
    fi
}

if [ -z "${EDICT_TEST_ROOT:-}" ]; then
    EDICT_TEST_ROOT=$(second_filesystem)
fi
if [ -n "$EDICT_TEST_ROOT" ]; then
    export EDICT_TEST_ROOT
else
    unset EDICT_TEST_ROOT
    skipped="$skipped
  moving files between drives (no second filesystem found; set EDICT_TEST_ROOT)"
fi

check "version" same_version
check "formatting" cargo fmt --all --check
check "clippy" cargo clippy --workspace --all-targets --locked -- -D warnings
# These also compare docs/reference.md with the generated text.
check "tests" cargo test --workspace --locked
check_with cargo-deny "licences and advisories" cargo deny --log-level error check
check_with slint-tr-extractor "translation template" tools/i18n-check.sh
check_with shellcheck "shell scripts" shellcheck tools/*.sh packaging/linux/*.sh
check_with desktop-file-validate "desktop entry" desktop-file-validate crates/app/assets/edict.desktop

[ -z "$skipped" ] || echo "Skipped:$skipped"
if [ -n "$failed" ]; then
    echo "Failed:$failed" >&2
    exit 1
fi
echo "All checks passed."
