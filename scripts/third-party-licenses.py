#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.md for the crates linked into the release library.

Run from the repository root: python3 scripts/third-party-licenses.py > THIRD-PARTY-LICENSES.md
"""
import json
import pathlib
import subprocess

LICENSE_NAMES = ("license", "licence", "copying", "notice")
# License files fetched from upstream for crates that do not ship one in the published package.
FALLBACK_DIR = pathlib.Path(__file__).resolve().parent / "licenses"

meta = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-unknown-linux-gnu"]
    )
)
resolved = {n["id"] for n in meta["resolve"]["nodes"]}
root = pathlib.Path(__file__).resolve().parent.parent

print("# Third-party licenses\n")
print("`libbng_tune.so` includes code from the following projects.\n")

# The precompiled ISPC kernels shipped inside intel_tex_2 are Intel's ISPC Texture Compressor.
intel = root / "tools/third_party/ispc_texcomp/license.txt"
print("## Intel ISPC Texture Compressor (kernels inside intel_tex_2)\n")
print("License: MIT\n\n```\n" + intel.read_text().strip() + "\n```\n")

# src/ui/cef.rs is generated from the CEF C API headers.
print("## Chromium Embedded Framework (struct definitions in src/ui/cef.rs)\n")
print("License: BSD-3-Clause\n\n```\n" + (FALLBACK_DIR / "cef.txt").read_text().strip() + "\n```\n")

for pkg in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if pkg["id"] not in resolved or pkg["name"] == "bng-tune":
        continue
    crate_dir = pathlib.Path(pkg["manifest_path"]).parent
    files = sorted(
        f for f in crate_dir.iterdir() if f.is_file() and f.name.lower().startswith(LICENSE_NAMES)
    )
    print(f"## {pkg['name']} {pkg['version']}\n")
    print(f"License: {pkg['license']}")
    if pkg.get("authors"):
        print(f"Authors: {', '.join(pkg['authors'])}")
    if pkg.get("repository"):
        print(f"Source: {pkg['repository']}")
    print()
    fallback = FALLBACK_DIR / f"{pkg['name']}.txt"
    if not files and fallback.exists():
        files = [fallback]
    if not files:
        print("(No license file in the published crate or its repository; see the license expression above.)\n")
    for f in files:
        label = f"{f.name} (from upstream repository)" if f.parent == FALLBACK_DIR else f.name
        print(f"### {label}\n\n```\n{f.read_text(errors='replace').strip()}\n```\n")
