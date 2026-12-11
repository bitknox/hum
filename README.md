<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo/hum-dark.svg">
  <img src="docs/assets/logo/hum-light.svg" width="200" alt="hum">
</picture>
</h1>

<p>YouTube Music and Spotify in one terminal player.</p>

<p>
<a href="https://humtui.dev">humtui.dev</a>
&nbsp;·&nbsp;
<a href="https://github.com/bitknox/hum/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/bitknox/hum/ci.yml?branch=main&style=flat-square&label=ci&labelColor=0d121a&color=82a2ec" alt="CI" align="center"></a>
<a href="LICENSE"><img src="https://img.shields.io/github/license/bitknox/hum?style=flat-square&label=licence&labelColor=0d121a&color=343a57" alt="MIT licence" align="center"></a>
</p>

<br>

<img src="docs/assets/readme/hero.webp" width="884" alt="hum in a wide terminal: the cover of Ágætis byrjun by Sigur Rós on the left with Svefn-g-englar playing from Spotify, and Spotify's liked songs on the right">

<sub>Album art © the artists and their labels.</sub>

</div>

<br>

hum plays your YouTube Music and Spotify libraries from one window in the terminal: liked songs,
playlists, albums and the mixes each makes for you, with one queue and one search across both.
A 10 MB download, written in Rust, in 40 MB of memory. No hum account and no server. Your sign-ins
stay in files on your computer.

YouTube Music plays through mpv and yt-dlp. Spotify plays through Soloist, Spotify's own player
for developers, and needs Premium.

## Install

hum runs on macOS, Linux and Windows. On an Intel Mac it plays YouTube Music only: Spotify builds
Soloist for Apple silicon, Linux (x86-64 and ARM) and Windows (x86-64).

```sh
brew install bitknox/tap/hum      # macOS and Linux, with mpv, yt-dlp and Deno

scoop bucket add extras           # Windows
scoop bucket add hum https://github.com/bitknox/scoop-bucket
scoop install hum
```

Without Homebrew or Scoop, this script downloads the latest release, checks it and puts `hum` in
`~/.local/bin`:

```sh
curl -fsSL https://humtui.dev/install.sh | sh
```

To build from source: `cargo install --git https://github.com/bitknox/hum`.

Then start `hum`. The first time, it opens a setup screen that takes you through the rest one step
at a time. `hum setup` does the same in the terminal, and the setup is under Settings later. It:

- installs mpv, yt-dlp and Deno for YouTube Music, with Homebrew, Scoop or pacman when you have
  one. Otherwise it shows what's missing. yt-dlp needs Deno to run YouTube Music's scripts; Node
  or Bun does instead when one is installed already. Distribution packages of yt-dlp often lag behind YouTube
  Music's changes; the release on [yt-dlp's page](https://github.com/yt-dlp/yt-dlp#installation)
  keeps up.
- signs you in to YouTube Music and Spotify.
- opens [Spotify's page for Soloist's API key](https://developer.spotify.com/dashboard/soloist).
  Spotify asks each listener to make their own, and it needs Premium. Copy the key and hum takes
  it from the clipboard, or paste it.
- pairs Soloist, Spotify's player, with your account: pick "hum" in Spotify's devices menu once.

Each step works on its own too:

```sh
hum login youtube    # a window to sign in to YouTube Music, closed once you're in
hum login spotify    # approve hum at spotify.com/pair with the code it shows
hum login soloist    # Soloist's API key, typed or pasted without showing it
hum doctor           # says what's missing
```

The YouTube Music window needs Chrome, Edge, Brave or Chromium. With another browser, copy its
sign-in instead: `hum login youtube --browser firefox`, or safari, zen and others. A sign-in from
the window renews itself: once an hour, and whenever YouTube Music turns it down, hum opens YouTube
Music in that window's profile for a few seconds, out of sight, as a browser would.

hum downloads Soloist from Spotify the first time it starts, and again before each build expires.
Update hum the way you installed it. Once a day it asks GitHub whether a newer release is out, and
Settings says so when one is.

## Using it

hum opens where you left it, the same queue paused at the same moment. `space` carries on.

The tabs along the top are Home, Queue, YouTube Music, Spotify, Search and Settings. `←` and `→`
walk through them, and through each service's lists on the way: Made For You, Liked songs,
Playlists, Albums and Browse. Browse holds new releases, the charts, and the moods and genres each
service curates. `enter` plays a song or opens a list, `a` adds to the queue instead, and `/`
searches both services at once. A song both have can show once, from the service Settings
prefers.

<img src="docs/assets/readme/now-playing.webp" width="420" align="right" alt="Now playing: the Dummy cover large in the middle, Glory Box by Portishead, its progress and the volume">

`v` gives the playing song the whole screen. The lyrics run beside the cover, timed to the song,
from its own service or from [LRCLIB](https://lrclib.net) when the service has no timing. Bars
under the cover move with the sound, like cava. They listen to your computer's output, so on
macOS the first song asks to let the terminal record system audio, and Linux needs `parec`.

`m` on a song goes to its artist or album, starts a radio of songs like it, adds it to a
playlist, or copies its link. On an album or a playlist, `m` saves it to your library or copies
it to the other service, song by song, as a new playlist. On an artist, it follows them.

`f` likes the playing song on its own service, so its recommendations learn from it. Outside the
queue, `d` unlikes a song, takes it out of your playlist, or deletes your playlist, after a
second press. In the queue, `J` and `K` move a song.

Play all on a Spotify playlist hands the list to Spotify, so its transitions apply and related
songs follow when the list ends. hum shows up as a device in Spotify's apps, and `c` lists your
other devices, to take over what the phone plays or send it elsewhere.

YouTube Music songs louder than Spotify are turned down to match, so a mixed queue stays at one
volume. Media keys work, the song shows in the system's Now Playing, and Discord shows it as your
status while Discord is open. With a token from [ListenBrainz](https://listenbrainz.org),
entered under Settings or with `hum login listenbrainz`, hum sends it what you play.

The mouse works too. Clicking a tab, a list or a row goes there, a second click plays, the
progress bar seeks, and the wheel scrolls. Shift-drag still selects text (option-drag in iTerm2).

Settings turns off any of the extras: the lyrics, LRCLIB, the bars, scrolling titles, even
volume, Discord and the mouse. A notification for each new song is there too, off until you
turn it on.

Covers show as images in terminals that can draw them, such as Ghostty, Kitty, WezTerm and iTerm2.
Under 100 columns the player folds into a strip along the bottom. The colours follow the
terminal's background, light or dark.

## Keys

| | | | |
| --- | --- | --- | --- |
| `space` | play, pause | `←` `→` | tabs and lists |
| `n` `p` | next, previous | `j` `k` `↑` `↓` | move |
| `,` `.` | 5 seconds back, ahead | `g` `G` | top, bottom |
| `-` `=` | volume | `enter` `esc` | in, back |
| `s` `r` | shuffle, repeat | `1`–`9` | a tab |
| `f` | like | `/` | search |
| `v` | now playing | `ctrl f` | find in the list |
| `l` `b` | lyrics, bars | `a` | add to the queue |
| `m` | menu | `d` | remove |
| `c` | Spotify devices | `J` `K` | move in the queue |
| `y` | copy the link | `R` | reload |
| `?` | every key | `q` | quit |

`←` and `→` move between places, and change a value in Settings. Any other key can change in
the config, and the old key stops doing its action:

```toml
[keys]
next = "ctrl+n"
like = "L"
```

A key is a letter, `space`, `ctrl+x`, `alt+x`, `shift+up`, `f1` to `f12`, `pageup` and the like.
The actions are `play_pause`, `next`, `previous`, `seek_back`, `seek_ahead`, `volume_down`,
`volume_up`, `shuffle`, `repeat`, `like`, `bars`, `lyrics`, `now_playing`, `song_menu`, `search`,
`find`, `reload`, `devices`, `copy_link`, `add_to_queue`, `remove`, `move_down`, `move_up`,
`down`, `up`, `top`, `bottom`, `half_down`, `half_up`, `help` and `quit`. `?` shows the keys as
set.

From another terminal, a script or a keyboard shortcut, `hum play`, `hum pause`, `hum toggle`,
`hum next` and `hum prev` control the hum that's running. `hum status` says what's playing, and
`hum status --json` says it for status bars.

## Config

`~/.config/hum/config.toml`, or `%APPDATA%\hum\config.toml` on Windows. Every option is in the
file with a comment, and Settings changes most of them. The old Windows console doesn't report its
background, so set `theme = "light"` there if yours is light.

## How it works

For YouTube Music, you sign in once in a browser window only hum uses, and hum keeps that
window's youtube.com cookies in a file only your user can read. It reads your library from
YouTube Music's web API with them, as the channel you last picked there; `channel = "@name"` in
the config picks another. It plays songs with mpv and yt-dlp, as 256 kbps AAC with Premium. While a song plays, hum asks yt-dlp for the next one, so it starts at once.

Spotify's library, search and Made For You come from its internal API, the one its own apps use,
through [spotatui's fork](https://github.com/LargeModGames/spotatui-librespot) of
[librespot](https://github.com/librespot-org/librespot). Signing in works like it does on a TV.
Playback goes to Soloist, and Soloist's API key goes from a hidden prompt to Soloist's own key
store, never to hum's config or logs.

hum isn't made by, or connected with, Spotify or Google. It uses APIs that aren't public, so a
change on their side can break part of it until hum catches up.

## Build

```sh
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

`hum __snapshot <dir>` draws every screen with made-up data into HTML files, to check a change to
the interface without a terminal. `tools/readme-shots.sh` makes this README's pictures, with real
songs and covers.

Before changing hum, read [CONTRIBUTING.md](CONTRIBUTING.md). Words in the interface and the docs
follow [docs/writing.md](docs/writing.md).

## Licence

MIT. See [LICENSE](LICENSE).
