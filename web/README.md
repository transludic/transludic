# Theseus web support

This directory contains the hosting implementation for running wasm output.

## Design notes

See <https://neugierig.org/software/blog/2026/05/theseus-wasm.html> for some
design notes particularly around how threading works.

## Developing

You need `vite` for serving. Install with `brew install vite` or `npm install`.

- `build-wasm.sh` in the root to build the wasm outputs.
- `npx vite` in this directory to run the dev server.

Vite will hot reload when you edit any input files.

# Releasing

- `npx vite build` to build the site.
- `npx vite preview` to run a web server to verify the built site works.

# Hosted build

`vite.host.config.js` builds a static site from `site/`: a landing page, the game page
(`play.html`) with a start screen (`start.ts`: a tap to start, which also starts audio on iOS,
then the download's progress), for the programs listed in `VITE_THESEUS_GAMES`. `config.ts`
documents its settings (`VITE_THESEUS_*`: where the files, indexes, glue and wasm modules are).
Without them, as in the dev server, the page works as before. The dev server's `?telemetry` and
`?remote` are left out of a hosted build.
