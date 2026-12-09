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

<p><a href="https://humtui.dev">humtui.dev</a></p>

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

<img src="docs/assets/readme/hero.webp" width="884" alt="hum in a wide terminal: the cover of Ágætis byrjun by Sigur Rós on the left with Svefn-g-englar playing from Spotify, and Spotify's liked songs on the right">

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
      <img src="docs/assets/readme/now-playing.webp" width="260" alt="The now playing view: the Dummy cover large in the middle, Glory Box by Portishead, its progress and the volume">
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

- hum starts where it stopped: the same queue, and the song paused at the moment you left it.
  `space` carries on.
- Play all on a Spotify playlist or album hands the whole list to Spotify, so its own
  transitions apply and Spotify keeps playing related songs when the list ends. The Queue tab
  then shows what Spotify plays next.
- Covers show as real images in terminals with image support, such as Ghostty, Kitty, WezTerm
  and iTerm2.
- Media keys work, and the song shows in the system's Now Playing.
- Your Discord status shows what's playing, with the cover and a link to the song, while the
  Discord app is open. Settings turns it off.
- The colours follow your terminal's theme, light or dark.
- Bars under the cover move with the music, like cava. They listen to your computer's sound
  output, so on macOS the first song asks to let your terminal record system audio. Linux needs
  `parec` (pulseaudio-utils, or PipeWire's Pulse support).
- Now playing (`v`) shows the lyrics beside the cover, timed to the song. When the song's service
  has no timing, hum asks [LRCLIB](https://lrclib.net), an open lyrics database, by title and
  artist. They glide to each new line. `l` there switches lyrics on and off, `b` anywhere does
  the same for the bars, and hum remembers.
- `m` on a song goes to its artist or its album, in now playing too. An artist's page lists
  their best-known songs, then their albums and singles, and on YouTube Music the artists fans
  also play.
- Browse, the last list in each service's tab, has new releases, the charts, and the moods and
  genres each service curates, each opening onto its playlists and albums.
- Start radio, also under `m`, fills the queue with songs like that one, as its service picks
  them. A song that's already playing carries on.
- Add to a playlist, under `m` as well, puts the song at the end of one of your playlists or in
  a new one. A playlist that holds the song already is marked.
- `f` likes the song that's playing on Spotify or YouTube Music itself, so their recommendations
  learn from it. A ♥ shows while it's liked.
- YouTube Music songs louder than Spotify plays its own are turned down to match, so a queue of
  both stays at one volume.
- Titles too long for their column scroll after a pause.
- The mouse works too. A click on a tab, a list or a row goes there, and a second click on a row
  plays or opens it. Clicking the progress bar seeks, the wheel scrolls lists and, over the
  volume, turns it. Shift-drag still selects text (option-drag in iTerm2).
- Settings turns each of these extras off.

## Install

hum runs on macOS, Linux and Windows. Spotify needs Soloist, which Spotify builds for Macs with
Apple silicon, Linux (x86-64 and ARM) and Windows (x86-64). On an Intel Mac, hum plays YouTube
Music only.

With Homebrew, on macOS or Linux. This also installs mpv, yt-dlp and Deno, which YouTube Music
plays through:

```sh
brew install bitknox/tap/hum
```

With Scoop, on Windows. mpv comes from Scoop's extras bucket:

```sh
scoop bucket add extras
scoop bucket add hum https://github.com/bitknox/scoop-bucket
scoop install hum
```

Without either, on macOS or Linux, this script downloads the latest release, checks it and puts
`hum` in `~/.local/bin`:

```sh
curl -fsSL https://humtui.dev/install.sh | sh
```

Then install mpv, yt-dlp and Deno (yt-dlp runs YouTube's player code in it) with your package
manager. Distribution packages of yt-dlp often lag behind YouTube's changes, so a recent release
from [yt-dlp's page](https://github.com/yt-dlp/yt-dlp#installation) is safer.

To build from source instead, with a recent Rust toolchain:
`cargo install --git https://github.com/bitknox/hum`.

Spotify needs a Premium account and an API key for Soloist. hum downloads Soloist from
Spotify the first time it starts and updates it before each build expires.

Then sign in. Settings (the last tab) walks through the same steps:

```sh
hum login youtube    # opens a window to sign in to YouTube Music, then closes it
hum login spotify    # approve hum at spotify.com/pair with the code it shows
hum login soloist    # asks for the API key without showing it, then pairs
hum doctor           # checks every part and says what's missing
hum
```

The YouTube Music window needs Chrome, Edge, Brave or Chromium. Without one, copy the sign-in
from the browser you use instead: `hum login youtube --browser firefox` (or safari, zen and
others).

The config lives in `~/.config/hum/config.toml` (`%APPDATA%\hum\config.toml` on Windows).
Every option is in the file with a comment, and Settings changes most of them.

The theme follows the terminal's background. The old Windows console doesn't say what its
background is, so set `theme = "light"` there if yours is light.

### Updating

Update hum the way you installed it: `brew upgrade hum`, `scoop update hum`, or the install
script again. Brew and Scoop update mpv, yt-dlp and Deno with it. A hum that is playing keeps
playing; the new one starts next time.

Once a day hum asks GitHub whether a newer release is out. When one is, Settings says so under
Version and Enter there shows the command for your install, and `hum doctor` says it too. hum
never updates itself. `check_updates = false` in the config stops the asking.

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
| `f` | like the song (again to unlike) | `a` | add to queue |
| `b` | bars on and off | `d` | remove (press twice outside the queue) |
| `c` | play on another Spotify device | `J` `K` | move a song down, up the queue |
| `l` | lyrics on and off (in now playing) | `m` | a song's artist, album, radio, playlists, link |
| `q` | quit | `R` | reload |
| `?` | all keys | `ctrl f` | find in the list |
| | | `y` | copy the link to a song, album, playlist or artist |

Outside the queue, `d` unlikes a liked song, takes a song out of your own playlist, or deletes
your own playlist. Each changes your account, so it asks for a second press. On Spotify, deleting
takes the playlist out of your library, as Spotify's apps do.

`c` lists your Spotify devices. Pick `hum` to take over what your phone plays, or another device
to send it there.

`←` and `→` only ever move between places: the tabs, and the lists inside the YouTube Music
and Spotify tabs. Nothing else takes them over.

Any other key can move. In the config file, `[keys]` gives an action a new key, and its old key
stops doing it:

```toml
[keys]
next = "ctrl+n"
like = "L"
```

A key is a letter, `space`, `ctrl+x`, `alt+x`, `shift+up`, `f1` to `f12`, `pageup` and the like.
The actions: `play_pause`, `next`, `previous`, `seek_back`, `seek_ahead`, `volume_down`,
`volume_up`, `shuffle`, `repeat`, `like`, `bars`, `lyrics`, `now_playing`, `song_menu`, `search`,
`find`, `reload`, `devices`, `copy_link`, `add_to_queue`, `remove`, `move_down`, `move_up`,
`down`, `up`, `top`, `bottom`, `half_down`, `half_up`, `help` and `quit`. `?` shows the keys as
you set them.

## From outside

`hum play`, `hum pause`, `hum toggle`, `hum next` and `hum prev` control the hum that's running,
from another terminal, a script or a keyboard shortcut. `hum status` says what's playing, and
`hum status --json` says it for status bars.

## How it works

YouTube Music. You sign in to YouTube Music in a browser window that only hum uses, and hum keeps
that window's sign-in cookies. It reads your library from YouTube Music's web API with them, and
plays songs with mpv and yt-dlp. It keeps YouTube's cookies and
no others, in a file only your user can read. With Premium, songs play as 256 kbps AAC. While a
song plays, hum asks yt-dlp for the next one, so it starts at once instead of eight seconds later.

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

Before changing hum, read [CONTRIBUTING.md](CONTRIBUTING.md). Words in the interface and the docs
follow [docs/writing.md](docs/writing.md).

## Licence

MIT. See [LICENSE](LICENSE).
