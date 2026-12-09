# humtui.dev

hum's website: one page, built with [Astro](https://astro.build) and [Bun](https://bun.sh), served
by Cloudflare Pages at https://humtui.dev.

```sh
bun install
bun run dev        # http://localhost:4321
bun run build      # into dist/
bunx wrangler pages deploy dist --project-name hum-tui --branch main --commit-dirty=true
```

The screenshots come from `../docs/assets/readme`, the same files the README shows, made by
`tools/readme-shots.sh`. `public/install.sh` is the install script the page offers for macOS and
Linux, served at https://humtui.dev/install.sh. `og/card.html` draws the link preview,
`public/og.png`, with the command to render it at its top.

When a command, an install step or a feature the page shows changes in hum, change the page in
the same pull request and deploy it after the merge.
