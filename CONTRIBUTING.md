# Contributing

Thanks for helping. This page covers how to build and test hum and the rules every change
follows. By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md). To report a
vulnerability, follow [SECURITY.md](SECURITY.md) instead of opening an issue.

## Build and test

```sh
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The tests need no network and no accounts. For a change to the interface, run
`hum __snapshot <dir>` and open `<dir>/index.html`: it draws every screen with made-up library
data, so the change can be checked at several terminal sizes without signing in anywhere.

## Rules

- Never commit or paste cookies, tokens, Soloist API keys or `credentials.json`, not even
  expired ones. In issues and logs, share cookie names and lengths, never values.
- The Soloist API key only goes in through `hum login soloist` or the hidden field in Settings,
  and from there to `soloist setup-api-key`. Never on a command line, where other processes can
  read it.
- Don't redistribute Soloist. hum downloads it from Spotify on the user's machine.
- `←` and `→` move between places and nothing else may take them over.
- Every visual extra, such as scrolling titles or motion, has its own switch in Settings.
- Motion is interruptible and never makes a key press wait.
- Words in the app and the docs follow [docs/writing.md](docs/writing.md).

## Pull requests

- Keep them small: one change, with its tests and docs.
- Open them against `main`. CI has to pass.
- Write commit messages as a plain sentence about what changed and why.
- Attach before and after screenshots for interface changes.
