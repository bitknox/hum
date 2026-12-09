#!/bin/sh
# Install hum from its latest release on GitHub, for macOS and Linux:
#
#   curl -fsSL https://humtui.dev/install.sh | sh
#
# It puts the hum binary in ~/.local/bin (or $HUM_INSTALL_DIR), after checking the archive
# against the checksum published beside it. With Homebrew, `brew install bitknox/tap/hum`
# installs hum and everything it plays with instead.

set -eu

repo="bitknox/hum"
dir="${HUM_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
fail() { say "hum: $*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || fail "this needs curl."
command -v tar >/dev/null 2>&1 || fail "this needs tar."

case "$(uname -s)" in
  Darwin) os=apple-darwin ;;
  Linux) os=unknown-linux-gnu ;;
  *) fail "this script is for macOS and Linux. On Windows: scoop bucket add hum https://github.com/bitknox/scoop-bucket, then scoop install hum." ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch=aarch64 ;;
  x86_64 | amd64) arch=x86_64 ;;
  *) fail "there's no hum build for $(uname -m) yet." ;;
esac
target="$arch-$os"

# The latest release's tag, from where GitHub's "latest" link redirects.
tag=$(curl -fsSI "https://github.com/$repo/releases/latest" | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/##p')
[ -n "$tag" ] || fail "couldn't find hum's latest release."
version=${tag#v}
name="hum-$version-$target"
url="https://github.com/$repo/releases/download/$tag/$name.tar.gz"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
say "Downloading hum $version for $target"
curl -fsSL "$url" -o "$tmp/$name.tar.gz" || fail "no hum $version build for $target."
curl -fsSL "$url.sha256" -o "$tmp/$name.tar.gz.sha256" || fail "couldn't download the checksum."

want=$(cut -d ' ' -f 1 "$tmp/$name.tar.gz.sha256")
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
else
  got=$(shasum -a 256 "$tmp/$name.tar.gz" | cut -d ' ' -f 1)
fi
[ "$want" = "$got" ] || fail "the download doesn't match its checksum. Nothing was installed."

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$dir"
cp "$tmp/$name/hum" "$dir/hum"
chmod 755 "$dir/hum"
say "Installed hum $version in $dir"

case ":$PATH:" in
  *":$dir:"*) ;;
  *) say "" && say "$dir isn't on your PATH. Add it in your shell's profile:" && say "  export PATH=\"$dir:\$PATH\"" ;;
esac

missing=""
for tool in mpv yt-dlp deno; do
  command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
if [ -n "$missing" ]; then
  say ""
  say "YouTube Music also needs:$missing"
  if [ "$os" = apple-darwin ]; then
    say "  brew install$missing"
  else
    say "  Install them with your package manager. yt-dlp and Deno are also on their own sites."
  fi
fi
say ""
say "Then run: hum login youtube (or hum login spotify), and hum."
