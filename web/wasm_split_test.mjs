// Which functions web/wasm_split.py moves out of a program's module (build-wasm.sh; issue 3013): in tc's IR
// mode the translated code is in LLVM's functions, whose names don't have the DLL's crate, and a pattern
// that matches nothing fails the build. The modules hold only a names section, and a stand-in for
// Binaryen's wasm-split writes down what it was asked to move.
// Run: node web/wasm_split_test.mjs   (node 22 and python3; no build, no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const web = import.meta.dirname;
const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmsplit-"));

const leb = (n) => {
  const out = [];
  do {
    const b = n & 0x7f;
    n >>>= 7;
    out.push(n ? b | 0x80 : b);
  } while (n);
  return out;
};
const str = (s) => [...leb(Buffer.byteLength(s)), ...Buffer.from(s)];
const module = (names) => {
  const map = [...leb(names.length), ...names.flatMap((n, i) => [...leb(i), ...str(n)])];
  const body = [...str("name"), 1, ...leb(map.length), ...map];
  return Uint8Array.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 0, ...leb(body.length), ...body]);
};

// The stand-in: the manifest kept as moved.txt, a file per module, the program's module unchanged.
const tool = join(tmp, "wasm-split");
writeFileSync(tool, `#!/usr/bin/env python3
import re, shutil, sys
a = sys.argv
manifest, prefix, out = (a[a.index(k) + 1] for k in ("--manifest", "--out-prefix", "-o"))
text = open(manifest).read()
open(${JSON.stringify(join(tmp, "moved.txt"))}, "w").write(text)
for block in text.strip().split("\\n\\n"):
    open(prefix + block.split("\\n")[0] + ".wasm", "wb").write(b"\\0asm")
shutil.copy(a[-1], out)
`);
chmodSync(tool, 0o755);

const PATTERN = String.raw`dxd_(softdrv|ipdrv)\[[0-9a-f]+\]::generated::(?:part_\d+::)?f_`;
const COLD = String.raw`(?:${PATTERN})|(?:dxd_\w+\[[0-9a-f]+\]::generated::(cold)_\d+::)`;
function split(names, { pattern = PATTERN, args = [] } = {}) {
  const path = join(tmp, "dxd_prog_bg.wasm");
  writeFileSync(path, module(names));
  rmSync(join(tmp, "moved.txt"), { force: true });
  rmSync(join(tmp, "dxd_prog.split.json"), { force: true });
  const r = spawnSync("python3", ["-I", join(web, "wasm_split.py"), path, pattern, tool, ...args], { encoding: "utf8" });
  const moved = {};
  if (existsSync(join(tmp, "moved.txt"))) {
    for (const block of readFileSync(join(tmp, "moved.txt"), "utf8").trim().split("\n\n")) {
      const [mod, ...fns] = block.split("\n");
      moved[mod] = fns;
    }
  }
  return { rc: r.status, out: r.stdout + r.stderr, moved, json: existsSync(join(tmp, "dxd_prog.split.json")) };
}

const fn = (crate, addr, part = "part_00") => `dxd_${crate}[9e6e41c402a6d525]::generated::${part}::f_${addr}`;
const core = [fn("core", "10101000"), "t_10101000", "tcc_10101000", fn("zlast", "10500000"), "t_10500000"];
const soft = [fn("softdrv", "10201000"), fn("softdrv", "10202000")];
const ip = [fn("ipdrv", "10301000")];
const others = ["dxd_softdrv[9e6e41c402a6d525]::generated::init", "winapi[c7bb54bc00fdcac9]::user32::wsprintf", "memcpy",
  "tcir_vga_write_1", "tcir_rep_movs", "__wbg_now_10201000ab12cd34", "__wbindgen_10201000"];
try {
  // Rust mode: the matching functions, and nothing else.
  let r = split([...core.slice(0, 1), ...soft, ...ip, ...others]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: soft, ipdrv: ip });
  assert.ok(r.json);

  // IR mode: LLVM's functions go with the wrapper at their address: every form of name, and a part of a
  // large function, whose address is inside that function. The other modules' stay, on both sides.
  const ir = ["t_10201000", "tcc_10201000", "t_10201000_ret", "t_10201000_windows_145", "x87_slow_10202000_b0_x871",
    "tg_10201000", "tcir_iat_10201000", "t_10201a40"];
  r = split([...core, ...soft, ...ip, ...others, ...ir, "t_10301000"]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [...soft, ...ir], ipdrv: [...ip, "t_10301000"] });
  assert.match(r.out, /3 translated functions split out, with 9 of LLVM's/);

  // A small module's functions are directly in `generated`; its init stays.
  const small = "dxd_softdrv[9e6e41c402a6d525]::generated::f_10201000";
  r = split([...core, small, "t_10201000", others[0]]);
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { softdrv: [small, "t_10201000"] });

  // Prune to profile: a DLL's cold functions go to the cold module, LLVM's code of them too, whatever the DLL.
  const cold = fn("core", "10102000", "cold_00");
  writeFileSync(join(tmp, "list"), "10102000\n");
  r = split([...core, cold, "t_10102000", ...soft], { pattern: COLD, args: [`cold=${join(tmp, "list")}`] });
  assert.equal(r.rc, 0, r.out);
  assert.deepEqual(r.moved, { cold: [cold, "t_10102000"], softdrv: soft });

  // Nothing to split out: the build fails, with or without images, and says so.
  writeFileSync(join(tmp, "img"), "x");
  for (const args of [[], [`softdrv=${join(tmp, "img")}`]]) {
    r = split([...core, ...others], { args });
    assert.equal(r.rc, 1, r.out);
    assert.match(r.out, /no function matches/);
    assert.ok(!r.json);
  }
  // So does an image without its functions, but for a pruned build, where they may all be cold.
  r = split([...core, ...soft], { args: [`ipdrv=${join(tmp, "img")}`] });
  assert.equal(r.rc, 1, r.out);
  assert.match(r.out, /no function of theirs matches .*: ipdrv/);
  r = split([...core, cold, ...soft], { pattern: COLD, args: [`ipdrv=${join(tmp, "img")}`, `cold=${join(tmp, "list")}`] });
  assert.equal(r.rc, 0, r.out);

  console.log("wasm_split_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
