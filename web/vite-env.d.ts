// The build-time settings config.ts reads (vite replaces them with their values).
interface ImportMetaEnv {
  readonly VITE_THESEUS_HOSTED?: string;
  readonly VITE_THESEUS_DATA?: string;
  readonly VITE_THESEUS_INDEX?: string;
  readonly VITE_THESEUS_EXE?: string;
  readonly VITE_THESEUS_WASM?: string;
  readonly VITE_THESEUS_GAMES?: string;
  readonly VITE_THESEUS_DIAG?: string;
  readonly VITE_THESEUS_SHIP_RA?: string;
  readonly VITE_THESEUS_SHIP_UT?: string;
  readonly VITE_THESEUS_SHIP_DUKE?: string;
  readonly VITE_THESEUS_SHIP_SC?: string;
  readonly VITE_THESEUS_RELATIVE?: string;
}
interface ImportMeta {
  readonly env: ImportMetaEnv;
}
