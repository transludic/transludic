# Quake assembly and x87 precision

Both modes of the translated renderer reproduced all 973 frame records byte for byte when the native VC 7.1 executable used the same significand precision. The original VC executable remains the baseline. These controls isolate the precision difference for `demo1`.

| Native executable | Nearest / chop / ceil precision | End hash | Images matching original VC | Matching tc mode |
|---|---|---|---|---|
| `native.exe` | 64 / 24 / 24 | `7b43861c` | 973 | — |
| `all53.exe` | 53 / 53 / 53 | `25564991` | 48 | Default |
| `pc53.exe` | 53 / 24 / 24 | `2914bb6c` | 833 | `THESEUS_X87_PC=1` |

The default first differs from the original at frame 17. Enabling guest precision control leaves 140 differing images, frames 826–965 inclusive. Changing only the native 64-bit setting to 53 bits reproduces those differences exactly. The printed time, position and angles agree across all runs. This comparison does not test the full extended exponent range or establish equivalence on other workloads.

The measured x86-64 tc IR build used revision `cbaad7324fb8363fe40d2aa7866be651bce0d5cd` and executable SHA-256 `bd2edf19aca655b53b475fccfda2d36795df25b86460e3ac43840f01d9f2888d`. The VC controls ran under Wine 12.

## What changes

The control-word setup routine at guest address `0x4334ea` uses three `or ah, imm8` instructions. Only bits 0 and 1 of the immediates change. Those bits set x87 precision. Bits 2 and 3 select the rounding direction and stay unchanged.

| File offset | Guest address | Original | `pc53` | `all53` |
|---|---|---|---|---|
| `0x334fa` | `0x4334fa` | `03` | `02` | `02` |
| `0x33505` | `0x433505` | `0c` | `0c` | `0e` |
| `0x33510` | `0x433510` | `08` | `08` | `0a` |

| File | SHA-256 |
|---|---|
| Original VC `qbench_asm.exe` | `9f0663fe5ef840a64fcb15d2b885a1cb87e958fa524bd3412f1a4999464bae4f` |
| `pc53.exe` | `6489c2a13eec7b132a3ff38428d68139fffd70191c965ae955ae8769fbc75f28` |
| `all53.exe` | `8a2a4f79b03ae2f55e2786b7b53adcce9e31fd6dd579e04174f127e88d3e427b` |
| Original VC frame log | `9bf57ab19c2c572cef2c9cbd51bb4365e008fd0e99233f9ca50dab36c87aafec` |
| `pc53` and tc with guest precision enabled | `cfca30bd49b99aab297a95151d10be3144a074ca1af56ab22db0f08495e9a4b9` |
| `all53` and default tc | `a3c87a915f350cb0418bc86235c0cce2806723ac0626c91a1fd0ea14bfd2a069` |

## Reproduce

Use absolute paths. Set `PE` to the original VC executable, `IR` to the translated Linux executable, `ID1` to the benchmark's game data directory and `WINEPREFIX` to an initialized scratch Wine prefix. Put Wine 12 on `PATH` and make SDL3 available to the Linux loader. Run from the repository root in Bash. The helper requires a new output directory, checks the input hash and verifies every changed byte.

```bash
set -euo pipefail
tool="$PWD/doc/tcir-gaps/asm_precision.py"
export WINEPREFIX
work="$WINEPREFIX/drive_c/asm-precision"
python3 "$tool" prepare "$PE" "$work"
cd "$work"
cp -R "$ID1" id1
for tag in native pc53 all53
do
    wine "C:\\asm-precision\\$tag.exe" -hashlog "$tag.hashlog" +timedemo demo1 >"$tag.log" 2>&1
done

mkdir t
cp native.exe t/qbench_asm.exe
cp -R "$ID1" t/id1
export THESEUS_HEADLESS=1 SDL_AUDIODRIVER=dummy SDL_VIDEODRIVER=dummy
export THESEUS_CWD='C:\t'
export THESEUS_CMDLINE='C:\t\qbench_asm.exe -hashlog qbench_asm.hashlog +timedemo demo1'
env -u THESEUS_X87_PC "$IR" >default.log 2>&1
mv t/qbench_asm.hashlog default.hashlog
THESEUS_X87_PC=1 "$IR" >pc-on.log 2>&1
mv t/qbench_asm.hashlog pc-on.hashlog
python3 "$tool" check "$work"
```

The check verifies the pinned native logs and compares both translated logs as raw bytes, including line endings, both hashes and all printed state.
