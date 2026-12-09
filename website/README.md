# humtui.dev

hum's website: one page, built with [Astro](https://astro.build) and [Bun](https://bun.sh), served
by Cloudflare Pages at https://humtui.dev.

```sh
bun install
bun run dev        # http://localhost:4321
bun run build      # into dist/
```

Every push to main that touches `website/`, `docs/assets/` or `Cargo.toml` deploys the site
(`.github/workflows/site.yml`). Run that workflow by hand from the Actions tab to deploy without
a change, or deploy from here:

```sh
bunx wrangler pages deploy dist --project-name hum-tui --branch main --commit-dirty=true
```

The screenshots come from `../docs/assets/readme`, the same files the README shows, made by
`tools/readme-shots.sh`. `public/install.sh` is the install script the page offers for macOS and
Linux, served at https://humtui.dev/install.sh. `og/card.html` draws the link preview,
`public/og.png`, with the command to render it at its top.

The now playing window under "Leave it open all day" plays timed lyrics from
`src/data/lyrics.lrc`, burned into the page at build time. `scripts/lyrics.py` fetches them from
LRCLIB; without the file the window says there are no lyrics.

When a command, an install step or a feature the page shows changes in hum, change the page in
the same pull request. The merge deploys it.
