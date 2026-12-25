"""Writes a runtime package's manifest.json to stdout (docs/runtime-builds.md).

Called by package.sh: python3 -I manifest.py --platform ... --stage ... (see the arguments below).
The manifest records what was built from what, with which flags, what licence each part is under,
what the libraries need from the system, and the SHA-256 of every file in the package.
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

# What each source becomes in the package, and its licence (SPDX).
ROLES = {
    "ffmpeg": ("shared library (libav*, libsw*)", "LGPL-2.1-or-later"),
    "mpv": ("shared library (libmpv)", "LGPL-2.1-or-later"),
    "libplacebo": ("static, inside libmpv", "LGPL-2.1-or-later"),
    "libass": ("static, inside libmpv", "ISC"),
    "freetype": ("static, inside libmpv", "FTL"),
    "harfbuzz": ("static, inside libmpv", "MIT"),
    "fribidi": ("static, inside libmpv", "LGPL-2.1-or-later"),
    "libdisplay-info": ("static, inside libmpv", "MIT"),
    "dav1d": ("static, inside libavcodec", "BSD-2-Clause"),
    "zlib": ("static, inside libavcodec, libavformat and libmpv", "Zlib"),
    "shaderc": ("static, inside libmpv", "Apache-2.0"),
    "glslang": ("static, inside libmpv",
                "BSD-3-Clause AND BSD-2-Clause AND MIT-Khronos-old AND Apache-2.0 AND AML-glslang"
                " AND GPL-3.0-or-later WITH Bison-exception-2.2"),
    "spirv-tools": ("static, inside libmpv", "Apache-2.0"),
    "spirv-headers": ("headers, and tables generated from them inside libmpv", "MIT"),
    "spirv-cross": ("static, inside libmpv", "MIT"),
    "nv-codec-headers": ("headers only", "MIT"),
    "wayland-protocols": ("protocol code generated into libmpv", "MIT"),
    "wayland": ("linked against; the host's libwayland is used", "MIT"),
    "pipewire": ("linked against; the host's libpipewire is used", "MIT"),
    "llvm-mingw": ("toolchain", "Apache-2.0 WITH LLVM-exception"),
}


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def sources(sources_txt: Path, src_dir: Path, platform: str) -> list[dict]:
    out = []
    for line in sources_txt.read_text().splitlines():
        fields = line.split()
        if not fields or fields[0].startswith("#"):
            continue
        name, version, kind, platforms, pin, urls = fields
        if platform not in platforms.split(","):
            continue
        url = urls.split("|")[0]
        tarball = src_dir / (f"{name}-{version}.tar.gz" if kind == "git" else url.rsplit("/", 1)[1])
        role, licence = ROLES.get(name, ("", ""))
        entry = {"name": name, "version": version, "role": role, "license": licence, "url": url}
        if kind == "git":
            entry["commit"] = pin
            entry["tarball"] = tarball.name
            entry["sha256"] = sha256(tarball)
        else:
            entry["tarball"] = tarball.name
            entry["sha256"] = pin
        entry["in_source_offer"] = kind != "tool"
        out.append(entry)
    return out


def flags(work: Path) -> dict[str, list[str]]:
    return {p.stem: p.read_text().split("\n")[:-1] for p in sorted((work / "flags").glob("*.txt"))}


def ffmpeg_config(work: Path) -> dict:
    text = (work / "build/ffmpeg/config.h").read_text()
    get = lambda key: re.search(rf'^#define {key} "(.*)"$', text, re.M).group(1)  # noqa: E731
    return {"license": get("FFMPEG_LICENSE"), "configuration": get("FFMPEG_CONFIGURATION").strip()}


def mpv_config(work: Path) -> dict:
    text = (work / "build/mpv/config.h").read_text()
    features = re.findall(r"^#define HAVE_(\w+) 1$", text, re.M)
    configuration = re.search(r'^#define CONFIGURATION "(.*)"$', text, re.M).group(1)
    licence = "LGPL-2.1-or-later" if "-Dgpl=false" in configuration else "GPL-2.0-or-later"
    # shaderc and SPIRV-Tools are Apache-2.0, which combines with LGPL version 3 but not 2.1.
    if licence == "LGPL-2.1-or-later" and "SHADERC" in features:
        licence = "LGPL-3.0-or-later"
    return {
        "license": licence,
        "configuration": configuration,
        "features": sorted(f.lower().replace("_", "-") for f in features),
    }


def needs(deps: Path, shipped: set[str]) -> dict:
    by_file: dict[str, list[str]] = {}
    for line in deps.read_text().splitlines():
        file, dep = line.split(": ", 1)
        by_file.setdefault(file, []).append(dep)
    system = sorted({d for ds in by_file.values() for d in ds if d.lower() not in shipped})
    return {"system": system, "by_file": by_file}


def main() -> None:
    ap = argparse.ArgumentParser()
    for arg in ("platform", "name", "stage", "work", "sources", "sources-txt", "deps"):
        ap.add_argument(f"--{arg}", required=True)
    a = ap.parse_args()
    stage, work = Path(a.stage), Path(a.work)

    files = []
    for p in sorted(stage.rglob("*")):
        if p.is_symlink():
            files.append({"path": str(p.relative_to(stage)), "symlink": os.readlink(p)})
        elif p.is_file() and p.name != "manifest.json":
            files.append({"path": str(p.relative_to(stage)), "size": p.stat().st_size, "sha256": sha256(p)})
    shipped = {Path(f["path"]).name.lower() for f in files}

    def run(*cmd: str) -> str:
        try:
            return subprocess.run(cmd, capture_output=True, text=True, check=True).stdout.strip()
        except (OSError, subprocess.CalledProcessError):
            return ""

    env = os.environ
    mpv = mpv_config(work)
    manifest = {
        "schema": 1,
        "name": a.name,
        "platform": f"{a.platform}-x64",
        # The strictest of what's in the package: libmpv's (FFmpeg's libraries have their own below).
        "license": mpv["license"],
        "build": {
            "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "commit": env.get("GITHUB_SHA") or run("git", "rev-parse", "HEAD"),
            "run": (f"{env['GITHUB_SERVER_URL']}/{env['GITHUB_REPOSITORY']}/actions/runs/{env['GITHUB_RUN_ID']}"
                    if "GITHUB_RUN_ID" in env else None),
            "image": env.get("RUNTIME_BUILD_IMAGE"),
            "compiler": (run(env.get("CC", "cc").split()[-1], "--version").splitlines() or [""])[0],
        },
        "ffmpeg": ffmpeg_config(work),
        "mpv": mpv,
        "configure_flags": flags(work),
        "sources": sources(Path(a.sources_txt), Path(a.sources), a.platform),
        "needs_from_system": needs(Path(a.deps), shipped),
        "files": files,
    }
    json.dump(manifest, sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
