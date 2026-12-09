import { defineConfig } from "astro/config";

export default defineConfig({
  site: "https://humtui.dev",
  // The screenshots live in ../docs/assets/readme, next to the README that also uses them.
  vite: {
    server: { fs: { allow: [".."] } },
    // The CSS minifier folds animation-timeline into the animation shorthand, which browsers
    // reject, so every scroll animation would vanish. The stylesheet is small; gzip does the rest.
    build: { cssMinify: false },
  },
});
