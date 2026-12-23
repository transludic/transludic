#!/usr/bin/env python3
"""Prepare or verify the Quake assembly precision controls in asm-precision.md."""

import argparse
import hashlib
from pathlib import Path


# File offsets of the three OR AH,imm8 immediates in the VC 7.1 executable.
OFFSETS = (0x334FA, 0x33505, 0x33510)
SETTINGS = {
    "native": (0x03, 0x0C, 0x08),
    "pc53": (0x02, 0x0C, 0x08),
    "all53": (0x02, 0x0E, 0x0A),
}
PE = {
    "native": "9f0663fe5ef840a64fcb15d2b885a1cb87e958fa524bd3412f1a4999464bae4f",
    "pc53": "6489c2a13eec7b132a3ff38428d68139fffd70191c965ae955ae8769fbc75f28",
    "all53": "8a2a4f79b03ae2f55e2786b7b53adcce9e31fd6dd579e04174f127e88d3e427b",
}
LOG = {
    "native": "9bf57ab19c2c572cef2c9cbd51bb4365e008fd0e99233f9ca50dab36c87aafec",
    "pc53": "cfca30bd49b99aab297a95151d10be3144a074ca1af56ab22db0f08495e9a4b9",
    "all53": "a3c87a915f350cb0418bc86235c0cce2806723ac0626c91a1fd0ea14bfd2a069",
}


def check_digest(name, data, expected):
    digest = hashlib.sha256(data).hexdigest()
    if digest != expected:
        raise SystemExit(f"Unexpected SHA-256 for {name} ({digest})")
    print(digest, name)


def prepare(source, dest):
    original = source.read_bytes()
    check_digest(source, original, PE["native"])
    dest.mkdir()  # Require a fresh directory. Never change the supplied PE.
    for name, settings in SETTINGS.items():
        data = bytearray(original)
        for offset, old, new in zip(OFFSETS, SETTINGS["native"], settings):
            if data[offset - 2 : offset + 1] != bytes([0x80, 0xCC, old]):
                raise SystemExit(f"Unexpected instruction at {offset - 2:#x}")
            data[offset] = new
        (dest / f"{name}.exe").write_bytes(data)


def check_images(dest):
    original = (dest / "native.exe").read_bytes()
    for name, settings in SETTINGS.items():
        exe = dest / f"{name}.exe"
        data = exe.read_bytes()
        check_digest(exe.name, data, PE[name])
        diff = {i: v for i, v in enumerate(data) if original[i] != v}
        expected = {i: v for i, v in zip(OFFSETS, settings) if original[i] != v}
        if diff != expected or any((original[i] ^ v) & ~3 for i, v in diff.items()):
            raise SystemExit(f"Unexpected changes in {exe.name}")
        for i, v in diff.items():
            print(f"  file {i:#x}  {original[i]:02x} -> {v:02x}")


def check_logs(dest):
    logs = {}
    for name, digest in LOG.items():
        path = dest / f"{name}.hashlog"
        data = path.read_bytes()
        check_digest(path.name, data, digest)
        logs[name] = data
    native = logs["native"].splitlines()
    if [int(row.split()[0]) for row in native] != list(range(1, 974)):
        raise SystemExit("Missing native frames")
    for tag, control in [("default", "all53"), ("pc-on", "pc53")]:
        data = (dest / f"{tag}.hashlog").read_bytes()
        if data != logs[control]:
            raise SystemExit(f"{tag} differs from {control}")
        rows = data.splitlines()
        counts = [
            sum(a.split()[i] == b.split()[i] for a, b in zip(native, rows))
            for i in (1, 2)
        ]
        print(f"{tag} equals {control}, matches with unmodified VC {counts} of 973")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    make = sub.add_parser("prepare", help="make three control PEs in a new directory")
    make.add_argument("source", type=Path)
    make.add_argument("dest", type=Path)
    sub.add_parser("check", help="verify the PEs and all five logs").add_argument(
        "dest", type=Path
    )
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(args.source, args.dest)
    check_images(args.dest)
    if args.action == "check":
        check_logs(args.dest)


if __name__ == "__main__":
    main()
