// Build-time settings for a hosted build of the page (a static site), from VITE_THESEUS_*
// variables. The dev server sets none of them. (The `host` branch has the full set; this is the
// part private entries need.)

/** A hosted build: only the programs it ships. Private programs' entries are left out. */
export const HOSTED = import.meta.env.VITE_THESEUS_HOSTED === "1";
