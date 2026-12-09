# hum

A terminal player for YouTube Music and Spotify, in Rust with ratatui. YouTube Music plays
through mpv and yt-dlp; Spotify's library comes from its internal API (spotatui's librespot fork,
`src/spotify/`) and playback goes to Soloist (`src/player/soloist.rs`).

## Checks

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
hum __snapshot <dir>      # every screen as HTML with made-up data; check UI changes here
tools/readme-shots.sh     # the README's pictures, real songs and covers
```

The website is in `website/` (see its README). Releases come from pushing a `v*` tag:
`.github/workflows/release.yml` builds every target, publishes the release and pushes the
Homebrew formula and Scoop manifest that `packaging/render.py` writes.

## Rules

- "YouTube Music", never "YouTube": they are different services.
- Never print, log or commit cookie values, tokens, `credentials.json` or the Soloist API key.
  Cookie names and lengths are fine. The key only goes through `hum login soloist` or the hidden
  Settings field, piped to `soloist setup-api-key`; never `-k`.
- Don't redistribute Soloist. hum downloads it from Spotify's CDN on the user's machine.
- `←` `→` only move between places (tabs, and a service's lists). Enter goes in, Esc goes back.
- Every visual extra has its own switch in Settings under Look. Nothing on screen animates in
  answer to a key: the screen changes at once.
- macOS, Linux and Windows must all work. Keep platform code behind one seam.
- Words people read follow `docs/writing.md`.
- When a command, install step or feature changes, update the README and `website/` with it.
