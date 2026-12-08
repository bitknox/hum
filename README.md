<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo/hum-dark.svg">
  <img src="docs/assets/logo/hum-light.svg" width="200" alt="hum">
</picture>
</h1>

<h3>Your YouTube Music and Spotify libraries in one terminal player.</h3>

<p>
Liked songs, playlists, albums and Made For You, side by side. One queue, one search, album art in the terminal.
</p>

<p>
<a href="#install">Install</a>
&nbsp;·&nbsp;
<a href="#keys">Keys</a>
&nbsp;·&nbsp;
<a href="#how-it-works">How it works</a>
&nbsp;·&nbsp;
<a href="#build-from-source">Build</a>
</p>

<p>
<a href="https://github.com/bitknox/hum/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/bitknox/hum/ci.yml?branch=main&style=flat-square&label=ci&labelColor=0d121a&color=82a2ec" alt="CI"></a>
<a href="LICENSE"><img src="https://img.shields.io/github/license/bitknox/hum?style=flat-square&label=licence&labelColor=0d121a&color=343a57" alt="MIT licence"></a>
</p>

<br>

<img src="docs/assets/readme/hero.webp" width="884" alt="hum in a wide terminal: the cover of Mezzanine by Massive Attack on the left with Teardrop playing from Spotify, and Spotify's liked songs on the right">

<sub>Real songs and covers. The album art belongs to the artists and their labels.</sub>

</div>

<br>

hum plays YouTube Music and Spotify from one keyboard-driven screen. Songs from both services
share a queue, and a search looks in both at once. Each service plays through its own engine:
YouTube Music through mpv and yt-dlp, Spotify through Soloist, Spotify's own player for
developers. There is no hum account and no server. Your sign-ins stay in files on your computer.

<table>
  <tr>
    <td width="33%" align="center" valign="top">
      <img src="docs/assets/readme/now-playing.webp" width="260" alt="The now playing view: the Kid A cover large in the middle, the song, its progress and the volume">
      <br><br>
      <b>Now playing</b>
      <br>
      Press <code>v</code> for the cover full screen, with a progress bar in a colour taken from it.
    </td>
    <td width="33%" align="center" valign="top">
      <img src="docs/assets/readme/made-for-you.webp" width="260" alt="Spotify's Made For You in hum: shelves of mixes, the DJ, Discover Weekly and Release Radar">
      <br><br>
      <b>Made For You</b>
      <br>
      Daily Mixes, Discover Weekly, Release Radar and the DJ, as Spotify's apps show them.
    </td>
    <td width="33%" align="center" valign="top">
      <img src="docs/assets/readme/narrow.webp" width="260" alt="hum in a narrow terminal: the queue, with the player as a strip along the bottom">
      <br><br>
      <b>Any width</b>
      <br>
      Under 100 columns the player folds into a strip along the bottom.
    </td>
  </tr>
</table>

Also in hum:

- Play all on a Spotify playlist or album hands the whole list to Spotify, so its own
  transitions apply and Spotify keeps playing related songs when the list ends. The Queue tab
  then shows what Spotify plays next.
- Covers show as real images in terminals with image support, such as Ghostty, Kitty, WezTerm
  and iTerm2.
- Media keys work, and the song shows in the system's Now Playing (macOS and Linux).
- Your Discord status shows what's playing, with the cover and a link to the song, while the
  Discord app is open. Settings turns it off.
- The colours follow your terminal's theme, light or dark.
- Titles too long for their column scroll after a pause, and the tab underline glides between
  tabs. Settings turns either off.

## Install

hum runs on macOS, Linux and Windows. Spotify needs Soloist, which Spotify builds for Macs with
Apple silicon, Linux (x86-64 and ARM) and Windows (x86-64). On an Intel Mac, hum plays YouTube
Music only.

There are no release builds yet. Install from source with a recent Rust toolchain:

```sh
cargo install --git https://github.com/bitknox/hum
```

YouTube Music needs mpv, yt-dlp and Deno (yt-dlp runs YouTube's player code in it). On macOS:

```sh
brew install mpv yt-dlp deno
```

On Linux, install them with your package manager. Distribution packages of yt-dlp often lag
behind YouTube's changes, so a recent release from [yt-dlp's
page](https://github.com/yt-dlp/yt-dlp#installation) is safer. On Windows, install them with
Scoop or winget so they're on the `PATH`.

Spotify needs a Premium account and an API key for Soloist. hum downloads Soloist from
Spotify the first time it starts and updates it before each build expires.

Then sign in. Settings (the last tab) walks through the same steps:

```sh
hum login youtube --browser chrome   # copies your YouTube Music sign-in from that browser
hum login spotify                    # approve hum at spotify.com/pair with the code it shows
hum login soloist                    # asks for the API key without showing it, then pairs
hum doctor                           # checks every part and says what's missing
hum
```

The config lives in `~/.config/hum/config.toml` (`%APPDATA%\hum\config.toml` on Windows).
Every option is in the file with a comment, and Settings changes most of them.

On Windows, media keys and the system's Now Playing don't work yet, and the theme can't follow
the terminal's background, so set `theme = "light"` if yours is light.

## Keys

| Playback | | Browse | |
| --- | --- | --- | --- |
| `space` | play or pause | `1`–`9` | go to a tab |
| `n` `p` | next, previous | `←` `→` | tabs and lists |
| `,` `.` | 5 seconds back, ahead | `j` `k` or `↑` `↓` | move |
| `-` `=` | volume | `g` `G` | top, bottom |
| `s` | shuffle | `enter` | play or open |
| `r` | repeat | `esc` | back |
| `v` | now playing | `/` | search |
| `q` | quit | `a` | add to queue |
| `?` | all keys | `d` | remove from queue |

`←` and `→` only ever move between places: the tabs, and the lists inside the YouTube Music
and Spotify tabs. Nothing else takes them over.

## How it works

YouTube Music. hum reads your library from YouTube Music's web API with the sign-in cookies it
copied from your browser, and plays songs with mpv and yt-dlp. It keeps YouTube's cookies and
no others, in a file only your user can read. With Premium, songs play as 256 kbps AAC.

Spotify. Your library, search and Made For You come from Spotify's internal API, the one its own
apps use, through [spotatui's fork](https://github.com/LargeModGames/spotatui-librespot) of
[librespot](https://github.com/librespot-org/librespot). Signing in works like
signing in on a TV: hum shows a code and you approve it at spotify.com/pair. Playback goes to
Soloist, which shows up in Spotify's device list as `hum`, so the Spotify app on your phone can
control it too.

Soloist's API key goes from a hidden prompt straight to Soloist's own key store. hum never writes
it to its config or its logs.

hum is not made by, or connected with, Spotify or Google. It uses APIs that aren't public, and a
change on their side can break a part of it until hum catches up.

## Build from source

```sh
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
```

`hum __snapshot <dir>` draws every screen with made-up library data into HTML files, so a
change to the interface can be checked without a terminal. `tools/readme-shots.sh` makes the
pictures in this README the same way, with real songs and their covers.

[CONTRIBUTING.md](CONTRIBUTING.md) has the rules for changes, and
[docs/writing.md](docs/writing.md) covers the words hum shows and the docs.

## Licence

MIT. See [LICENSE](LICENSE).
