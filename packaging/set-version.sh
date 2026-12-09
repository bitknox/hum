#!/usr/bin/env bash
# Set hum's version in Cargo.toml and Cargo.lock, in this checkout only, so a release build
# carries the version it is released as and `cargo build --locked` still agrees. The release
# workflow runs it in each build; nothing is committed back.
#
#   packaging/set-version.sh 0.2.1
set -euo pipefail

version="${1:?usage: packaging/set-version.sh VERSION}"
root="$(git rev-parse --show-toplevel)"
# hum's own entries: the first version line in Cargo.toml, and the one after name = "hum" in
# Cargo.lock. Both files use \n line endings on every system.
perl -0pi -e 's/^version = "[^"]*"/version = "'"$version"'"/m' "$root/Cargo.toml"
perl -0pi -e 's/(\nname = "hum"\nversion = )"[^"]*"/$1"'"$version"'"/' "$root/Cargo.lock"

grep -q "^version = \"$version\"$" "$root/Cargo.toml"
grep -A1 '^name = "hum"$' "$root/Cargo.lock" | grep -q "^version = \"$version\"$"
echo "set-version.sh: hum $version"
