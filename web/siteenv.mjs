// The hosted build's settings from the environment (vite.host.config.js): SITE_OUT, SITE_BASE,
// SITE_SOURCEMAP_DIR, read as UTSUSHI_<name> first, then the old name THESEUS_<name>, as the
// program's variables are (envvar, envname.ts). A new name that is set, even to "", wins.
/** `name` (without its prefix, e.g. "SITE_OUT") from `env`, or undefined. */
export function siteEnv(name, env = process.env) {
  return env[`UTSUSHI_${name}`] ?? env[`THESEUS_${name}`];
}
