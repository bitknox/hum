#!/usr/bin/env bash
# The version the next release takes: Cargo.toml's, or the next patch once that version has a
# release. Raising Cargo.toml's version is how a minor or major release starts; patches number
# themselves. Reads the release tags (v1.2.3) in the checkout.
#
#   packaging/next-version.sh          # prints the version, such as 0.2.1
#   packaging/next-version.sh --test   # its own checks
set -euo pipefail

# A version as one number that sorts, or nothing for a name that isn't MAJOR.MINOR.PATCH.
key() {
  [[ "$1" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || return 1
  printf '%05d%05d%05d\n' "${BASH_REMATCH[1]}" "${BASH_REMATCH[2]}" "${BASH_REMATCH[3]}"
}

# next BASE TAG...: the version after BASE, given the tags already released.
next() {
  local base="$1"
  shift
  key "$base" >/dev/null || {
    echo "next-version.sh: Cargo.toml's version, $base, is not MAJOR.MINOR.PATCH" >&2
    return 1
  }
  local line="${base%.*}" patch="${base##*.}" newest="" tag v
  for tag in "$@"; do
    v="${tag#v}"
    [[ "$tag" == v* ]] && key "$v" >/dev/null || continue
    # A patch of the same MAJOR.MINOR that is already out moves this one past it.
    if [[ "${v%.*}" == "$line" ]] && ((${v##*.} >= patch)); then
      patch=$((${v##*.} + 1))
    fi
    if [[ -z "$newest" || "$(key "$v")" > "$(key "$newest")" ]]; then
      newest="$v"
    fi
  done
  local version="$line.$patch"
  if [[ -n "$newest" && ! "$(key "$version")" > "$(key "$newest")" ]]; then
    echo "next-version.sh: the next release would be $version, which is not newer than v$newest." \
      "Raise the version in Cargo.toml, now $base, above it." >&2
    return 1
  fi
  echo "$version"
}

if [[ "${1:-}" == --test ]]; then
  expect() {
    local want="$1" got
    shift
    got="$(next "$@" 2>/dev/null)" || got=fails
    [[ "$got" == "$want" ]] || {
      echo "next-version.sh: next $* gave $got, not $want" >&2
      exit 1
    }
  }
  expect 0.1.0 0.1.0
  expect 0.1.1 0.1.0 v0.1.0
  expect 0.2.0 0.2.0 v0.1.0 v0.1.4
  expect 0.2.3 0.2.0 v0.1.0 v0.2.0 v0.2.2 v0.2.1
  expect 0.2.1 0.2.0 v0.2.0 v0.2.0-rc.1 other
  expect fails 0.1.0 v0.2.0
  expect fails 0.1
  echo "next-version.sh: ok"
  exit 0
fi

root="$(git rev-parse --show-toplevel)"
base="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)"
# shellcheck disable=SC2046
next "$base" $(git -C "$root" tag --list 'v*')
