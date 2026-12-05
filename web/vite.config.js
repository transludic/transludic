import { resolve } from "node:path";
import { defineConfig } from "vite";
import { wasmGzip } from "./wasmgzip.js";

export default defineConfig({
  base: "./",
  // The programs' modules gzipped (wasmgzip.js).
  plugins: [wasmGzip(import.meta.dirname)],
  build: {
    rolldownOptions: {
      input: {
        main: resolve(import.meta.dirname, "index.html"),
        sbtalker: resolve(import.meta.dirname, "sbtalker/index.html"),
      },
    },
  },
});
