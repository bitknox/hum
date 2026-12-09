#!/usr/bin/env python3
"""Write the Homebrew formula and the Scoop manifest for one release.

    packaging/render.py 0.2.0 dist/ out/

reads the .sha256 files the release workflow writes beside each archive in dist/ and writes
out/hum.rb (for bitknox/homebrew-tap) and out/hum.json (for bitknox/scoop-bucket). A target
missing from dist/ is left out of both.
"""

import json
import sys
from pathlib import Path

REPO = "https://github.com/bitknox/hum"
DESC = "Your YouTube Music and Spotify libraries in one terminal player"


def sha(dist: Path, name: str) -> str | None:
    f = dist / f"{name}.sha256"
    return f.read_text().split()[0] if f.exists() else None


def main() -> None:
    version, dist, out = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    out.mkdir(parents=True, exist_ok=True)
    url = lambda name: f"{REPO}/releases/download/v{version}/{name}"

    def block(os_name: str, arches: list[tuple[str, str]]) -> str:
        parts = []
        for arch, target in arches:
            name = f"hum-{version}-{target}.tar.gz"
            h = sha(dist, name)
            if h:
                parts.append(f'    on_{arch} do\n      url "{url(name)}"\n      sha256 "{h}"\n    end')
        return f"  on_{os_name} do\n" + "\n".join(parts) + "\n  end\n" if parts else ""

    formula = (
        "# Written by packaging/render.py in bitknox/hum for each release. Don't edit by hand.\n"
        "class Hum < Formula\n"
        f'  desc "{DESC}"\n'
        '  homepage "https://humtui.dev"\n'
        f'  version "{version}"\n'
        '  license "MIT"\n\n'
        + block("macos", [("arm", "aarch64-apple-darwin"), ("intel", "x86_64-apple-darwin")])
        + block("linux", [("arm", "aarch64-unknown-linux-gnu"), ("intel", "x86_64-unknown-linux-gnu")])
        + "\n"
        '  depends_on "deno"\n'
        '  depends_on "mpv"\n'
        '  depends_on "yt-dlp"\n\n'
        "  def install\n"
        '    bin.install "hum"\n'
        "  end\n\n"
        "  test do\n"
        '    assert_match version.to_s, shell_output("#{bin}/hum --version")\n'
        "  end\n"
        "end\n"
    )
    (out / "hum.rb").write_text(formula)

    win = f"hum-{version}-x86_64-pc-windows-msvc"
    h = sha(dist, f"{win}.zip")
    if h:
        manifest = {
            "version": version,
            "description": DESC,
            "homepage": "https://humtui.dev",
            "license": "MIT",
            "depends": ["extras/mpv", "yt-dlp", "deno"],
            "architecture": {
                "64bit": {"url": url(f"{win}.zip"), "hash": h, "extract_dir": win},
            },
            "bin": "hum.exe",
            "checkver": "github",
            "autoupdate": {
                "architecture": {
                    "64bit": {
                        "url": f"{REPO}/releases/download/v$version/hum-$version-x86_64-pc-windows-msvc.zip",
                        "hash": {"url": "$url.sha256"},
                        "extract_dir": "hum-$version-x86_64-pc-windows-msvc",
                    }
                }
            },
        }
        (out / "hum.json").write_text(json.dumps(manifest, indent=4) + "\n")


if __name__ == "__main__":
    main()
