#!/usr/bin/env python3
"""Compiles the replacement shaders with DXC (sandbox helper).

Replicates the release shader pass: every source in shaders/replace is
compiled to target/shader-replace/<name>.dxil (optimized, reflection
stripped), the metadata sidecars (.views/.interface/...) are copied
byte-identical, and the one Blackwell compute replacement also gets its
unoptimized (-Od) sidecar under shader-replace/nvidia-od/. Shaders whose
name is in RETIRED (crates/vicecry-gpu/src/retired_shaders.rs) are skipped
so clean installs never ship retired replacements.
"""

import re
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SRC = REPO / "shaders" / "replace"
OUT = REPO / "target" / "shader-replace"
DXC = Path("/home/z/my-project/work/tools/dxc/bin/dxc")

PROFILES = {
    ".compute.hlsl": "cs_6_6",
    ".pixel.hlsl": "ps_6_6",
    ".vertex.hlsl": "vs_6_6",
    ".mesh.hlsl": "ms_6_6",
}
METADATA_SUFFIXES = (".views", ".interface", ".cbvs", ".srvs", ".tsrvs", ".tuavs")
SHADOW_STEM = "191ecaed66eea3b1.compute"  # the one Blackwell (-Od) sidecar variant


def retired_shaders() -> set[str]:
    """Parse the RETIRED list exactly as the release script does."""
    text = Path(
        REPO / "crates" / "vicecry-gpu" / "src" / "retired_shaders.rs"
    ).read_text()
    text = re.sub(r"(?m)//.*$", "", text)
    blocks = re.findall(
        r"(?ms)^[ \t]*const RETIRED:\s*&\[&str\]\s*=\s*&\[(.*?)\];", text
    )
    if len(blocks) != 1:
        raise SystemExit("Expected one RETIRED shader list in retired_shaders.rs")
    names = set()
    for entry in blocks[0].split(","):
        entry = entry.strip()
        if not entry:
            continue
        m = re.fullmatch(r'"([0-9a-f]{16})\.(?:compute|pixel|vertex|mesh)"', entry)
        if not m:
            raise SystemExit(f"Invalid RETIRED shader entry: {entry!r}")
        names.add(m.group(1))
    return names


def run_dxc(source: Path, profile: str, out: Path, optimize: bool) -> None:
    cmd = [
        str(DXC),
        "-T", profile,
        "-HV", "2021",
        "-I", str(SRC),
        str(source),
        "-Fo", str(out),
    ]
    cmd += ["-O3", "-Qstrip_reflect"] if optimize else ["-Od"]
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        print(result.stdout[-2000:])
        print(result.stderr[-2000:], file=sys.stderr)
        raise SystemExit(f"DXC failed for {source.name} ({profile})")
    blob = out.read_bytes()
    if optimize and (len(blob) < 32 or blob[:4] != b"DXBC"):
        raise SystemExit(f"DXC produced no DXBC container for {source.name}")


def main() -> None:
    retired = retired_shaders()
    OUT.mkdir(parents=True, exist_ok=True)
    compiled = 0
    copied = 0
    for source in sorted(SRC.iterdir()):
        name = source.name.lower()
        profile = next(
            (p for suffix, p in PROFILES.items() if name.endswith(suffix)), None
        )
        if profile is not None:
            stem = source.name[: -len(".hlsl")].lower()
            if stem in retired:
                continue
            out = OUT / f"{stem}.dxil"
            run_dxc(source, profile, out, optimize=True)
            compiled += 1
            if stem == SHADOW_STEM:
                od_dir = OUT / "nvidia-od"
                od_dir.mkdir(exist_ok=True)
                run_dxc(source, profile, od_dir / out.name, optimize=False)
                if (od_dir / out.name).read_bytes() == out.read_bytes():
                    raise SystemExit("Blackwell -Od sidecar is identical to -O3")
        elif name.endswith(METADATA_SUFFIXES):
            stem = source.name.split(".")[0].lower()
            if stem in retired:
                continue
            shutil.copyfile(source, OUT / source.name)
            copied += 1
    total = len(list(OUT.rglob("*")))
    print(f"compiled {compiled} shaders, copied {copied} metadata files, "
          f"{total} files in {OUT}")


if __name__ == "__main__":
    main()
