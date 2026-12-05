// The build-time settings config.ts reads (vite replaces them with their values).
interface ImportMetaEnv {
  readonly VITE_THESEUS_HOSTED?: string;
}
interface ImportMeta {
  readonly env: ImportMetaEnv;
}
