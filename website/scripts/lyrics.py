#!/usr/bin/env python3
"""Fetch a song's timed lyrics from LRCLIB (lrclib.net) into src/data/lyrics.lrc, where the
build burns them into the now playing window on the home page.

    python3 scripts/lyrics.py                      # Glory Box, Portishead, Dummy, 5:08
    python3 scripts/lyrics.py ARTIST TITLE ALBUM SECONDS

Prints how many lines it wrote, never the lines themselves. The window plays 1:37 to 3:07, so
the song needs timed lines there.
"""

import json
import pathlib
import sys
import urllib.parse
import urllib.request

artist, title, album, seconds = (sys.argv[1:5] if len(sys.argv) >= 5
                                 else ("Portishead", "Glory Box", "Dummy", "308"))
query = urllib.parse.urlencode(
    {"artist_name": artist, "track_name": title, "album_name": album, "duration": seconds})
req = urllib.request.Request(f"https://lrclib.net/api/get?{query}",
                             headers={"User-Agent": "hum-site (https://github.com/bitknox/hum)"})
try:
    with urllib.request.urlopen(req, timeout=20) as r:
        song = json.load(r)
except urllib.error.HTTPError as e:
    sys.exit(f"LRCLIB has no {title} by {artist} ({e.code}).")

lrc = song.get("syncedLyrics") or ""
if not lrc.strip():
    sys.exit(f"LRCLIB has {title} by {artist}, but without timed lines.")

out = pathlib.Path(__file__).resolve().parent.parent / "src" / "data" / "lyrics.lrc"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(lrc.strip() + "\n")
lines = sum(1 for line in lrc.splitlines() if line.strip())
print(f"Wrote {lines} timed lines to {out}. Build the site to burn them in.")
