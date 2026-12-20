#!/usr/bin/env python3
"""Packages the VICECRY release (sandbox helper, not part of the repo).

Checks both executables carry the run's single build ID, stages the payload
(exactly what the published zip holds: the two exes, version.json, docs,
get-runtimes.ps1 and the compiled shader pack), zips it, verifies the zip
by unpacking it, generates uninstall-files.nsh, builds ViceCrySetup.exe
with NSIS, writes SHA256SUMS.txt, refreshes the source archive and copies
everything to /home/z/my-project/download/.
"""

import hashlib
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
DOWNLOAD = Path("/home/z/my-project/download")
STAGE = Path("/home/z/my-project/work/release-stage")
PAYLOAD_NAME = "vicecry-win64"
VERSION = "1.3.1"
BUILD_ID = os.environ["VICECRY_BUILD_ID"]
BUILD_ID_RE = re.compile(rb"VICECRY-BUILD-ID:([0-9a-f]{12}-\d{14});")
# The embedded translation manifest's markers. Without them the runtime
# reports "missing or invalid manifest", drops the per-profile cache identity
# and every shader warm re-translates the whole corpus from zero.
MANIFEST_MARKERS = (b"profile nvidia ", b"profile amd ", b"programs ")
SHADER_RE = re.compile(r"^[0-9a-f]{16}\.(compute|pixel|vertex|mesh)\.(dxil|views|interface|cbvs|srvs|tsrvs|tuavs)$")


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def build_id_of(path: Path) -> list[str]:
    ids = BUILD_ID_RE.findall(path.read_bytes())
    return sorted({i.decode() for i in ids})


def require_build_id(name: str, path: Path) -> None:
    ids = build_id_of(path)
    if ids != [BUILD_ID]:
        found = ", ".join(ids) if ids else "none"
        raise SystemExit(
            f"{name} carries build ID {found}, expected {BUILD_ID}. "
            "Refusing to package a stale or foreign build."
        )


def main() -> None:
    runtime_exe = REPO / "target" / "x86_64-pc-windows-msvc" / "release" / "vicecry.exe"
    launcher_exe = (
        REPO / "launcher" / "src-tauri" / "target" / "x86_64-pc-windows-msvc"
        / "release" / "vicecry-launcher.exe"
    )
    version_stamp = (
        REPO / "launcher" / "src-tauri" / "target" / "x86_64-pc-windows-msvc"
        / "release" / "version.json"
    )
    shaders = REPO / "target" / "shader-replace"
    for path in (runtime_exe, launcher_exe, version_stamp):
        if not path.is_file():
            raise SystemExit(f"Missing build artifact: {path}")

    require_build_id("vicecry.exe", runtime_exe)
    require_build_id("vicecry-launcher.exe", launcher_exe)
    missing = [m for m in MANIFEST_MARKERS if m not in runtime_exe.read_bytes()]
    if missing:
        raise SystemExit(
            "vicecry.exe does not embed the translation manifest "
            f"(missing {b', '.join(missing).decode()}); the shader cache would "
            "rebuild from zero on every warm. Regenerate with "
            "REGEN_TABLE=1 cargo test -p vicecry-shader --test regen_table."
        )
    stamp = version_stamp.read_text()
    if f'"version": "{VERSION}"' not in stamp or f'"build_id": "{BUILD_ID}"' not in stamp:
        raise SystemExit(f"version.json does not match this build:\n{stamp}")

    if STAGE.exists():
        shutil.rmtree(STAGE)
    payload = STAGE / PAYLOAD_NAME
    payload.mkdir(parents=True)
    (payload / "scripts").mkdir()

    shutil.copyfile(runtime_exe, payload / "vicecry.exe")
    shutil.copyfile(launcher_exe, payload / "vicecry-launcher.exe")
    shutil.copyfile(version_stamp, payload / "version.json")
    for name in ("README.md", "CHANGELOG.md", "LICENSE"):
        shutil.copyfile(REPO / name, payload / name)
    shutil.copyfile(REPO / "scripts" / "get-runtimes.ps1", payload / "scripts" / "get-runtimes.ps1")

    shader_out = payload / "shader-replace"
    shader_out.mkdir()
    count = 0
    for source in sorted(shaders.rglob("*")):
        rel = source.relative_to(shaders).as_posix()
        target_dir = shader_out / Path(rel).parent
        if source.is_dir():
            continue
        if "/" not in rel and not SHADER_RE.match(source.name):
            raise SystemExit(f"Unexpected shader-pack entry: {rel}")
        target_dir.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target_dir / source.name)
        count += 1
    if count < 100:
        raise SystemExit(f"Only {count} shader files staged; refusing to ship.")

    zip_path = STAGE / f"{PAYLOAD_NAME}.zip"
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for file in sorted(payload.rglob("*")):
            if file.is_file():
                z.write(file, file.relative_to(payload).as_posix())

    # Verify the zip by unpacking it and re-checking the build IDs inside.
    with zipfile.ZipFile(zip_path) as z:
        names = z.namelist()
        for required in ("vicecry.exe", "vicecry-launcher.exe", "version.json"):
            if required not in names:
                raise SystemExit(f"The zip is missing {required}")
        exe_bytes = z.read("vicecry.exe")
        launcher_bytes = z.read("vicecry-launcher.exe")
        if any(m not in exe_bytes for m in MANIFEST_MARKERS):
            raise SystemExit("Zipped vicecry.exe lacks the embedded translation manifest")
        for label, blob in (("vicecry.exe", exe_bytes), ("vicecry-launcher.exe", launcher_bytes)):
            ids = sorted(set(BUILD_ID_RE.findall(blob)))
            if ids != [BUILD_ID.encode()]:
                raise SystemExit(f"Zipped {label} has build ID {ids}, expected {BUILD_ID}")
        if z.read("version.json") != stamp.encode():
            raise SystemExit("Zipped version.json differs from the built stamp")

    # NSIS uninstaller file list: every payload file the installer drops.
    uninstall = STAGE / "uninstall-files.nsh"
    with uninstall.open("w", newline="\n") as f:
        for file in sorted(payload.rglob("*")):
            if file.is_file():
                rel = file.relative_to(payload).as_posix()
                f.write(f'  Delete "$INSTDIR\\{rel}"\n')

    setup_path = STAGE / "ViceCrySetup.exe"
    nsis = subprocess.run(
        [
            os.environ.get("MAKENSIS", "makensis"),
            "-V2",
            f"-DVERSION={VERSION}",
            f"-DPAYLOAD={payload}",
            f"-DICON={REPO / 'launcher/src-tauri/icons/icon.ico'}",
            f"-DOUTFILE={setup_path}",
            f"-DUNINSTALL_FILES={uninstall}",
            REPO / "scripts" / "vicecry-setup.nsi",
        ],
        capture_output=True,
        text=True,
        env={**os.environ, "NSISDIR": os.environ.get("NSISDIR", "")},
    )
    if nsis.returncode != 0 or not setup_path.is_file():
        print(nsis.stdout[-3000:])
        print(nsis.stderr[-3000:], file=sys.stderr)
        raise SystemExit("NSIS failed to build ViceCrySetup.exe")

    sums = STAGE / "SHA256SUMS.txt"
    with sums.open("w", newline="\n") as f:
        for artifact in (zip_path, setup_path):
            f.write(f"{sha256(artifact)}  {artifact.name}\n")

    # Refresh the source archive with the same layout as a GitHub snapshot.
    source_zip = STAGE / "ViceCry-main.zip"
    skip_dirs = {"target", "node_modules", "dist", "release-stage", ".git", ".pnpm-store"}
    with zipfile.ZipFile(source_zip, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for file in sorted(REPO.rglob("*")):
            rel = file.relative_to(REPO)
            if any(part in skip_dirs for part in rel.parts):
                continue
            if file.is_file():
                z.write(file, f"ViceCry-main/{rel.as_posix()}")

    DOWNLOAD.mkdir(parents=True, exist_ok=True)
    for artifact in (zip_path, setup_path, sums, source_zip):
        shutil.copyfile(artifact, DOWNLOAD / artifact.name)
    shutil.copyfile(payload / "README.md", DOWNLOAD / "README.md")

    print(f"build id {BUILD_ID}")
    print(f"zip sha256       {sha256(zip_path)}")
    print(f"setup sha256     {sha256(setup_path)}")
    print(f"shader files     {count}")
    print(f"source zip files {len(zipfile.ZipFile(source_zip).namelist())}")


if __name__ == "__main__":
    main()
