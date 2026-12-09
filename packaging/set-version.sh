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
# Cargo.lock. Git on Windows checks both out with \r\n line endings, so each \n may follow a \r.
perl -0pi -e 's/^version = "[^"]*"/version = "'"$version"'"/m' "$root/Cargo.toml"
perl -0pi -e 's/(\r?\nname = "hum"\r?\nversion = )"[^"]*"/$1"'"$version"'"/' "$root/Cargo.lock"

tr -d '\r' <"$root/Cargo.toml" | grep -q "^version = \"$version\"$"
tr -d '\r' <"$root/Cargo.lock" | grep -A1 '^name = "hum"$' | grep -q "^version = \"$version\"$"
echo "set-version.sh: hum $version"
