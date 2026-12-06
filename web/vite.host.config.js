// The hosted build of the page (a static site; deusex-web publish/build.sh runs it): the landing
// page, the game page and their assets, from site/. Its settings come from VITE_THESEUS_*
// variables (config.ts). public/ isn't used: it holds the dev server's game files.
import { resolve } from "node:path";
import { defineConfig } from "vite";

const site = resolve(import.meta.dirname, "site");

/** The page's `./exe/${name}/...` URLs (host.ts exeUrl, worker.ts's wasm URL and glue import) are
 * patterns vite expands at build time, copying every program in exe/ into the build: what the
 * plain `vite build` (deploy.sh) wants, but a hosted build loads its programs from EXE_BASE and
 * WASM_BASE, and must not carry whatever the checkout's exe/ holds. Here those URLs are made
 * opaque to vite before it looks (the same URLs at run time; never used, with the bases set). */
const noExeAssets = {
  name: "theseus-no-exe-assets",
  enforce: "pre",
  transform(code, id) {
    if (!/[\/]web[\/](host|worker)\.ts$/.test(id)) return null;
    return code
      .replaceAll("new URL(`./exe/", "new URL(`${\"\"}./exe/")
      .replaceAll("import(`./exe/", "import(/* @vite-ignore */ `./exe/");
  },
};

export default defineConfig({
  root: site,
  plugins: [noExeAssets],
  worker: { plugins: () => [noExeAssets] }, // (worker.ts is built by the worker pipeline)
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
