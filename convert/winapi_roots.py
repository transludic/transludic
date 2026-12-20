# SPDX-License-Identifier: Apache-2.0
"""winapi's source roots: the core crate's win32/winapi/src, then every other winapi crate's
win32/winapi_*/src (the split-out leaf crates such as winapi_d3dx9, and the facade
winapi_facade, which re-exports them all as `winapi`), sorted. A top-level file or directory
under any root is a module of that one `winapi` ("d3dx9_27" in winapi_d3dx9 is `winapi::d3dx9_27`),
so whatever reads winapi's sources reads every root: convert/winapi_have.py (tc's --builtins),
audit-panics.py, audit-panic-tiers.py. win32/winapi_facade/build.rs scans the crates
win32/winapi_facade/leaves.rs lists (LEAF_CRATES); its every_dllexport_is_listed test globs the
same roots and fails on one the list misses."""
import glob
import os


def roots(src):
    """The source roots for `src`: given the core's src directory (<checkout>/win32/winapi/src),
    every winapi crate's src beside it; any other directory is its own only root."""
    src = os.path.normpath(os.path.abspath(src))
    crate = os.path.dirname(src)
    if os.path.basename(src) != "src" or os.path.basename(crate) != "winapi":
        return [src]
    win32 = os.path.dirname(crate)
    # A crate (its Cargo.toml), not any directory of that name (a leftover target or src dir): the
    # facade's every_dllexport_is_listed reads the same roots.
    return [src] + sorted(d for d in glob.glob(os.path.join(win32, "winapi_*", "src"))
                          if os.path.isdir(d) and os.path.isfile(os.path.join(os.path.dirname(d), "Cargo.toml")))


def checkout_roots(checkout):
    """The source roots of a checkout."""
    return roots(os.path.join(checkout, "win32", "winapi", "src"))
