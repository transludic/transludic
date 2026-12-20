// The build-time settings config.ts reads (vite replaces them with their values).
interface ImportMetaEnv {
  readonly VITE_THESEUS_HOSTED?: string;
  readonly VITE_THESEUS_DATA?: string;
  readonly VITE_THESEUS_INDEX?: string;
  readonly VITE_THESEUS_EXE?: string;
  readonly VITE_THESEUS_WASM?: string;
  readonly VITE_THESEUS_GAMES?: string;
  readonly VITE_THESEUS_D3D9_BACKEND?: string;
  readonly VITE_THESEUS_DIAG?: string;
  readonly VITE_THESEUS_SHIP_RA?: string;
  readonly VITE_THESEUS_SHIP_UT?: string;
  readonly VITE_THESEUS_SHIP_DUKE?: string;
  readonly VITE_THESEUS_SHIP_SC?: string;
  readonly VITE_THESEUS_SHIP_CRYSIS?: string;
  readonly VITE_THESEUS_RELATIVE?: string;
  readonly VITE_THESEUS_BUILD?: string;
  readonly VITE_THESEUS_TELEMETRY_URL?: string;
  readonly VITE_THESEUS_EVENTS_URL?: string;
  readonly VITE_THESEUS_TELEMETRY_FRAMES?: string;
  readonly VITE_THESEUS_COV_GAMES?: string;
  readonly VITE_THESEUS_COV_PERCENT?: string;
  readonly VITE_THESEUS_COV_BUILD?: string;
  readonly VITE_THESEUS_COV_EXE?: string;
  readonly VITE_THESEUS_COV_WASM?: string;
}
interface ImportMeta {
  readonly env: ImportMetaEnv;
}
