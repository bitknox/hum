# humtui.dev

hum's website: one page, built with [Astro](https://astro.build) and [Bun](https://bun.sh), served
by Cloudflare Pages at https://humtui.dev.

```sh
bun install
bun run dev        # http://localhost:4321
bun run build      # into dist/
```

Cloudflare Pages builds the site from this repository: every push to main deploys humtui.dev,
and every pull request gets a preview address. To deploy without pushing:

```sh
bunx wrangler pages deploy dist --project-name hum-tui --branch main --commit-dirty=true
```

The screenshots come from `../docs/assets/readme`, the same files the README shows, made by
`tools/readme-shots.sh`. `public/install.sh` is the install script the page offers for macOS and
Linux, served at https://humtui.dev/install.sh. `og/card.html` draws the link preview,
`public/og.png`, with the command to render it at its top.

The now playing window in the stage at the top plays Glory Box, then two instrumentals, from
the queue. Glory Box's timed lyrics come from `src/data/lyrics.lrc`, burned into the page at
build time; `scripts/lyrics.py` fetches them from LRCLIB, and without the file the window says
there are no lyrics.

The resizable hum in the platforms pane draws `public/widths.json`: the hero screen at every
width from 80 to 150 columns, written by `hum __snapshot --widths` at the end of
`tools/readme-shots.sh`.

When a command, an install step or a feature the page shows changes in hum, change the page in
the same pull request. The merge deploys it.
