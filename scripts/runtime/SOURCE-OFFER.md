# Source code for the LGPL libraries in this package

This package contains **libmpv** (mpv built with `-Dgpl=false`) and **FFmpeg** (built without
`--enable-gpl`, `--enable-nonfree` or `--enable-version3`). Both are licensed under the GNU Lesser
General Public License, version 2.1 or later. Other libraries are built into them statically;
`manifest.json` lists each one with its version, licence and source, and `licenses/` holds the
licence texts.

The libraries are dynamically linked by ghost-tv and can be replaced with compatible builds:
on Windows, replace the DLLs next to `ghost-tv.exe`; on Linux, extract the AppImage
(`--appimage-extract`) or point `LD_LIBRARY_PATH` at your own build.

The complete corresponding source code of the exact versions included, and the scripts used to
build them, is attached to each ghost-tv release on GitHub
(<https://github.com/quiet-ghost/ghost-tv/releases>) as `libmpv-…-sources.tar`, and will be
provided on request for at least three years from the release date. To rebuild, follow
`docs/runtime-builds.md` in `build-scripts.tar.gz`.
