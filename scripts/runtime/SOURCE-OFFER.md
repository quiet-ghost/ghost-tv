# Source code for the LGPL libraries in this package

This package contains **libmpv** (mpv built with `-Dgpl=false`) and **FFmpeg** (built without
`--enable-gpl`, `--enable-nonfree` or `--enable-version3`). Both are licensed under the GNU Lesser
General Public License, version 2.1 or later. Other libraries are built into them statically;
`manifest.json` lists each one with its version, licence and source, and `licenses/` holds the
licence texts.

On Windows, `libmpv-2.dll` also contains shaderc and SPIRV-Tools, which are under the Apache
License 2.0. That licence combines with version 3 of the LGPL but not with 2.1, so the Windows
`libmpv-2.dll` as a whole is offered under the LGPL, version 3.0 or later (mpv allows any later
version). Its texts are `licenses/mpv/COPYING.LGPLv3` and `COPYING.GPLv3`, which it builds on.

The libraries are dynamically linked by ghost-tv and can be replaced with compatible builds:
on Windows, replace the DLLs next to `ghost-tv.exe`; on Linux, extract the AppImage
(`--appimage-extract`) or point `LD_LIBRARY_PATH` at your own build.

The complete corresponding source code of the exact versions included, and the scripts used to
build them, is attached to each ghost-tv release on GitHub
(<https://github.com/quiet-ghost/ghost-tv/releases>) as `libmpv-…-sources.tar`, and will be
provided on request for at least three years from the release date. To rebuild, follow
`docs/runtime-builds.md` in `build-scripts.tar.gz`.
