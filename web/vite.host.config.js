// The hosted build of the page (a static site; deusex-web publish/build.sh runs it): the landing
// page, the game page and their assets, from site/. Its settings come from VITE_THESEUS_*
// variables (config.ts). public/ isn't used: it holds the dev server's game files.
import { resolve } from "node:path";
import { defineConfig } from "vite";

const site = resolve(import.meta.dirname, "site");
export default defineConfig({
  root: site,
  // "/" for a site at its domain's root (Cloudflare Pages); "./" (THESEUS_SITE_BASE) for one
  // served from any path (GitHub Pages' /<repo>/): every URL in the pages and modules relative.
  base: process.env.THESEUS_SITE_BASE ?? "/",
  publicDir: resolve(site, "public"),
  cacheDir: resolve(import.meta.dirname, ".vite-host"),
  envDir: false,
  build: {
    outDir: process.env.THESEUS_SITE_OUT ?? resolve(import.meta.dirname, "dist-host"),
    emptyOutDir: true,
    // Shown as is (no source maps): the page's code is open source anyway, but maps would carry paths.
    sourcemap: false,
    rolldownOptions: {
      input: {
        index: resolve(site, "index.html"),
        play: resolve(site, "play.html"),
      },
    },
  },
  server: { fs: { allow: [import.meta.dirname] } },
});
