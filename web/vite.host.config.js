// The hosted build of the page (a static site; deusex-web publish/build.sh runs it): the landing
// page, the game page and their assets, from site/. Its settings come from VITE_THESEUS_*
// variables (config.ts). public/ isn't used: it holds the dev server's game files.
import { resolve } from "node:path";
import { defineConfig } from "vite";
import { siteEnv } from "./siteenv.mjs";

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
    const out = code
      .replaceAll("new URL(`./exe/", "new URL(`${\"\"}./exe/")
      .replaceAll("import(`./exe/", "import(/* @vite-ignore */ `./exe/");
    // The edits stay within their lines: a line-for-line map keeps a coverage build's source maps
    // (THESEUS_SITE_SOURCEMAP_DIR) reaching host.ts and worker.ts.
    // (A publish build, without the variable, gets the plain string as before.)
    if (!mapsDir) return out;
    const lines = code.split("\n").length;
    return { code: out, map: { version: 3, sources: [id], sourcesContent: [code], names: [], mappings: "AAAA" + ";AACA".repeat(lines - 1) } };
  },
};

/** THESEUS_SITE_SOURCEMAP_DIR=<dir> (or UTSUSHI_SITE_SOURCEMAP_DIR, siteenv.mjs; coverage runs only: deusex-web tools/webcov.sh): source maps
 * are generated ("hidden": no sourceMappingURL in the modules) and moved out of the site into <dir>
 * as soon as they are written, at their paths in the site (assets/<module>.js.map). The site itself
 * never holds a map, so a publish from the same output can't carry one. */
const mapsDir = siteEnv("SITE_SOURCEMAP_DIR");
const mapsOut = {
  name: "theseus-maps-out",
  apply: "build",
  async writeBundle(options, bundle) {
    const { mkdirSync, renameSync } = await import("node:fs");
    const { dirname, join } = await import("node:path");
    for (const name of Object.keys(bundle)) {
      if (!name.endsWith(".map")) continue;
      const to = join(mapsDir, name);
      mkdirSync(dirname(to), { recursive: true });
      renameSync(join(options.dir, name), to);
    }
  },
};

export default defineConfig({
  root: site,
  plugins: mapsDir ? [noExeAssets, mapsOut] : [noExeAssets],
  worker: { plugins: () => (mapsDir ? [noExeAssets, mapsOut] : [noExeAssets]) }, // (worker.ts is built by the worker pipeline)
  // "/" for a site at its domain's root (Cloudflare Pages); "./" (THESEUS_SITE_BASE) for one
  // served from any path (GitHub Pages' /<repo>/): every URL in the pages and modules relative.
  base: siteEnv("SITE_BASE") ?? "/",
  publicDir: resolve(site, "public"),
  cacheDir: resolve(import.meta.dirname, ".vite-host"),
  envDir: false,
  build: {
    outDir: siteEnv("SITE_OUT") ?? resolve(import.meta.dirname, "dist-host"),
    emptyOutDir: true,
    // Shown as is (no source maps): the page's code is open source anyway, but maps would carry paths.
    // A coverage run's build (THESEUS_SITE_SOURCEMAP_DIR) has them, outside the site (mapsOut).
    sourcemap: mapsDir ? "hidden" : false,
    rolldownOptions: {
      input: {
        index: resolve(site, "index.html"),
        play: resolve(site, "play.html"),
      },
    },
  },
  server: { fs: { allow: [import.meta.dirname] } },
});
