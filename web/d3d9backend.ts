/** Which Direct3D 9 backend a program starts on: the page's `?d3d9=webgpu|gl` first, then the
 * program's own preference (`Program.d3d9Backend`, or the build's per-program setting from
 * publish/build.py, VITE_THESEUS_D3D9_BACKEND "prog=gl,..."), else WebGPU. WebGL 2 is still the
 * fallback when WebGPU has no working device (host.ts); a preference only chooses where to start
 * (e.g. a simple older game that starts faster, or reaches more devices, on WebGL 2). */
export type D3d9Backend = "webgpu" | "gl";

/** The build's per-program preferences: "halo_prog=gl,civ4_prog=webgpu" as a map. Unknown values
 * are left out. */
export function parseBackendMap(spec: string | undefined): Map<string, D3d9Backend> {
  const out = new Map<string, D3d9Backend>();
  for (const item of (spec ?? "").split(",")) {
    const [name, value] = item.split("=").map((s) => s.trim());
    if (name && (value === "webgpu" || value === "gl")) out.set(name, value);
  }
  return out;
}

/** The backend to try first for program `name`. */
export function d3d9Backend(
  params: URLSearchParams,
  name: string,
  program: { d3d9Backend?: D3d9Backend },
  build: Map<string, D3d9Backend>,
): D3d9Backend {
  // Any ?d3d9= but "webgpu" means WebGL 2, as before this setting.
  const asked = params.get("d3d9");
  if (asked !== null) return asked === "webgpu" ? "webgpu" : "gl";
  return program.d3d9Backend ?? build.get(name) ?? "webgpu";
}
