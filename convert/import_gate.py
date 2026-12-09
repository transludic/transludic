# SPDX-License-Identifier: Apache-2.0
"""import_gate.py <report.json> <accepted-file> [--accept]: fail a game build on Windows functions
that the program can reach but winapi doesn't implement, before compiling (a 15-25 minute build
that would only panic at the first call).

Read from tc --report-imports' JSON (tc/src/stubreport.rs). Flagged:
  - an import that panics when called (kind missing, todo, partial-todo, partial-panic; winapi's
    stub_kind: "fails" and "stub" log and return, so they only count) and whose tier is
    "direct" or "callback" (reached from the entries through direct calls, or through code
    addresses that reached code takes). The "export" and "indirect" tiers assume any indirect
    call may reach any code address: too noisy to gate on, so they only count;
  - a name the program looks up with GetProcAddress that winapi answers with NULL, at a direct
    or callback call site (a caller that doesn't check for NULL jumps to address 0);
  - a COM interface or class id (winapi iids.rs) in the program's images that winapi doesn't
    implement ("missing") or only fakes (every method a stub: "stub"), referred to by direct or
    callback code ("iid:<IID_name>", "clsid:<CLSID_name>"): what QueryInterface or
    CoCreateInstance would refuse or fake (a refused IID_IDirectSound3DBuffer, say, would leave
    3D sound effects as stub objects playing unattenuated). Reports from a tc without the
    GUID scan have no "guids" section: nothing is flagged for them.

The direct tier still over-approximates (error paths, branches never taken): a game may run
well with dozens of such entries. So each game keeps an accepted list, one key per line ("dll!func" or "gpa:Name"),
with an optional "# why" after it ("dll!func", "gpa:Name", "iid:IID_Name", "clsid:CLSID_Name"). The gate fails on keys not in it. --accept rewrites the file
with the current keys (keeping existing comments); use it only after looking at each new key.
PENDING (a game's first build only):
  A key is THEORETICAL when its only reach is the callback tier: every site that refers to it is in
  code reached only through a code address that reached code takes (a function pointer, a
  callback, a vtable), none in the direct tier, AND no run has hit it: it isn't in the game's
  imports.observed (beside the accepted list; one key per line, the keys run logs showed being
  called or looked up: "import <dll>!<func> is not implemented", a NULL GetProcAddress name, a
  refused interface). Direct-tier keys are never theoretical: they fail as before. (Keys reached
  only through the export or indirect tiers aren't flagged at all, now as before.)
  - FIRST BUILD: a game with neither imports.accepted nor imports.pending. Its theoretical keys
    are written to imports.pending and the build proceeds; its other new keys fail as usual.
  - LATER BUILDS: imports.pending is never added to. Its keys still pass while they stay
    theoretical; one that turns direct or observed fails, and must be fixed or accepted. Keys
    fixed (no longer flagged) or accepted (in imports.accepted, with a why) are pruned from it.
  - Before sharing a build, resolve every pending key (convert/import_gate.py --pending-count
    <accepted-file> prints the count).
Exit: 0 pass, 1 new keys, 2 bad input.
"""
import json
import os
import sys

GATED = ("direct", "callback")
PANICS = ("missing", "todo", "partial-todo", "partial-panic")
GUID_FLAGGED = ("missing", "stub")


def flagged(report):
    """{key: description} of the gated keys, and {key: its strongest gated tier}."""
    out, tiers = {}, {}
    for imp in report["imports"]:
        if imp["kind"] not in PANICS or imp["tier"] not in GATED:
            continue
        key = f'{imp["dll"]}!{imp["func"]}'
        use = imp["uses"][0] if imp.get("uses") else {}
        chain = " > ".join(use.get("chain", []))
        out[key] = f'{imp["kind"]}, {imp["tier"]}' + (f": {chain}" if chain else "")
        tiers[key] = imp["tier"]
    for gpa in report.get("getprocaddress", []):
        if "NULL" not in gpa["status"]:
            continue
        sites = [s for s in gpa.get("sites", []) if s["tier"] in GATED]
        if not sites:
            continue
        where = ", ".join(f'{s["module"]}@{s["site"]} ({s["tier"]})' for s in sites[:3])
        out[f'gpa:{gpa["name"]}'] = f'GetProcAddress returns NULL; called at {where}'
        tiers[f'gpa:{gpa["name"]}'] = best(s["tier"] for s in sites)
    for g in report.get("guids", []):
        if g["status"] not in GUID_FLAGGED or g["tier"] not in GATED:
            continue
        name = g["name"]
        key = ("clsid:" if name.startswith("CLSID_") else "iid:") + name
        sites = [f'{r["module"]}@{s["site"]} ({s["tier"]})' for r in g["refs"] for s in r["sites"]
                 if s["tier"] in GATED][:3]
        what = "missing" if g["status"] == "missing" else \
            f'stub ({g["stub_methods"]}/{g["methods"]} methods stubs)'
        out[key] = f'{g["family"]} interface {what} in winapi; referred to at {", ".join(sites)}'
        tiers[key] = best(s["tier"] for r in g["refs"] for s in r["sites"] if s["tier"] in GATED)
    return out, tiers


def best(tiers):
    """The strongest of some sites' tiers (direct before callback)."""
    tiers = set(tiers)
    return "direct" if "direct" in tiers else "callback" if "callback" in tiers else "?"


def load_accepted(path):
    acc = {}
    try:
        with open(path) as f:
            for line in f:
                body, _, why = line.partition("#")
                key = body.strip()
                if key:
                    acc[key] = why.strip()
    except FileNotFoundError:
        pass
    return acc


def load_keys(path):
    """The keys of a pending or observed list (comments after '#' ignored); None if no file."""
    if not os.path.exists(path):
        return None
    return list(load_accepted(path))


def write_pending(path, keys, now, created):
    with open(path, "w") as f:
        f.write("# Keys this game's first build let through as PENDING (convert/import_gate.py): reached\n"
                "# only through the callback tier and never seen in a run. Publishing needs this list\n"
                "# empty: fix each in winapi, or accept it in imports.accepted with a why. Written once\n"
                f"# ({created}); the gate only removes keys from it, never adds.\n")
        for k in keys:
            f.write(f"{k}  # {now.get(k, 'no longer flagged')}"[:300] + "\n")


def pending_count(accepted_path):
    """Keys still pending for the game whose accepted list is `accepted_path` (0 if none)."""
    pending = load_keys(os.path.join(os.path.dirname(accepted_path) or ".", "imports.pending")) or []
    acc = load_accepted(accepted_path)
    return len([k for k in pending if not acc.get(k)])


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--pending-count":
        print(pending_count(sys.argv[2]))
        return 0
    args = [a for a in sys.argv[1:] if a != "--accept"]
    if len(args) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    report_path, accepted_path = args
    try:
        with open(report_path) as f:
            report = json.load(f)
    except (OSError, ValueError) as e:
        print(f"import gate: can't read {report_path}: {e}", file=sys.stderr)
        return 2
    # A report that scanned nothing (no "imports" section, or no modules) is a broken scan, not a
    # clean program: "ran nothing" must not pass. (An empty imports list is fine: tc lists only
    # the imports winapi doesn't fully implement.)
    if not isinstance(report, dict) or not isinstance(report.get("imports"), list) or report.get("modules", 1) == 0:
        print(f"import gate: {report_path} scanned nothing (no imports section or no modules): bad input", file=sys.stderr)
        return 2
    now, tiers = flagged(report)
    if "guids" not in report:
        print("import gate: WARNING: IIDs not checked: this report has no \"guids\" section (a tc "
              "without the COM interface scan); COM interfaces winapi lacks or fakes go unflagged")
    acc = load_accepted(accepted_path)
    if "--accept" in sys.argv:
        with open(accepted_path, "w") as f:
            f.write("# Reachable Windows functions winapi doesn't implement, accepted for this game\n"
                    "# (convert/import_gate.py). One key per line; '# why' after it.\n")
            for key in sorted(now):
                why = acc.get(key, "")
                f.write(f"{key}  # {why}\n" if why else f"{key}\n")
        print(f"import gate: accepted {len(now)} keys into {accepted_path}")
        return 0
    game_dir = os.path.dirname(accepted_path) or "."
    pending_path = os.path.join(game_dir, "imports.pending")
    observed = set(load_keys(os.path.join(game_dir, "imports.observed")) or [])
    pending = load_keys(pending_path)
    first = pending is None and not os.path.exists(accepted_path)

    def theoretical(k):
        return tiers.get(k) == "callback" and k not in observed

    new = sorted(k for k in now if k not in acc)
    gone = sorted(k for k in acc if k not in now)
    if first:
        pending = [k for k in new if theoretical(k)]
        write_pending(pending_path, pending, now, "first build")
    pending = pending or []
    # Pending keys that stay theoretical pass; fixed or accepted ones are pruned.
    # (Accepted means accepted with a why: a bare key, as --accept writes, keeps it pending.)
    keep = [k for k in pending if k in now and not acc.get(k)]
    if pending and keep != pending:
        write_pending(pending_path, keep, now, "first build; pruned since")
    still = [k for k in keep if theoretical(k)]
    escalated = [k for k in keep if not theoretical(k)]
    # Escalated keys fail even when the accepted list has them bare (a bare key keeps a key pending).
    failing = [k for k in new if k not in still] + [k for k in escalated if k not in new]
    print(f"import gate: {len(now)} reachable unimplemented ({len(now) - len(new)} accepted, "
          f"{len(still)} pending, {len(failing)} new); {len(gone)} accepted keys now implemented or unreached")
    if gone:
        print("  no longer flagged (can be dropped from the accepted list): " + ", ".join(gone))
    if keep or first:
        print(f"import gate: PENDING ({len(still)} key{'s' if len(still) != 1 else ''}, {pending_path}"
              + ("; written now: this is the game's first build" if first else "") + "):")
        print("  theoretical reach only (callback tier, never seen in a run). The build goes on;"
              " resolve each (fix it in winapi, or accept it with a why) before sharing a build.")
        for k in still:
            print(f"  {k}: {now[k]}"[:400])
        for k in escalated:
            print(f"  {k}: NO LONGER THEORETICAL ({'seen in a run' if k in observed else tiers.get(k)}"
                  f" reach): fails below")
    if failing:
        print("import gate: FAILED. Implement these, or accept each after reading its path:")
        for k in failing:
            print(f"  {k}: {now[k]}"[:400])
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
