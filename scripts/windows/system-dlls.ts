/**
 * The DLLs every Windows 10 (1809 or later, any edition) has in System32, which a shipped program
 * may import without carrying them; with `api-ms-win-*` and `ext-ms-win-*` (API sets). Anything else a
 * shipped `.exe`, `.dll` or `.pyd` imports must be shipped too, or the build fails (build.ts). The
 * Visual C++ runtime isn't here: it ships beside what needs it.
 *
 * Left out on purpose, so an import of one fails the build: Media Foundation (`mf`, `mfplat`,
 * `mfreadwrite`) and `evr`, absent on N editions; `dxcore`, only on newer builds.
 */
export const WINDOWS_DLLS: ReadonlySet<string> = new Set(
  `
advapi32 avrt bcrypt bcryptprimitives cfgmgr32 combase comctl32 comdlg32 coremessaging credui crypt32 cryptbase cryptnet
cryptsp cryptui d2d1 d3d10warp d3d11 d3d12 d3d9 d3dcompiler_47 dbgcore dbghelp dcomp devobj dhcpcsvc dnsapi dwmapi dwrite
dxgi dxva2 fwpuclnt gdi32 gdiplus glu32 hid iertutil imagehlp imm32 iphlpapi kernel32 kernelbase ksuser ktmw32
mmdevapi mpr msacm32 mscms msctf msimg32 msvcp_win msvcrt mswsock ncrypt netapi32 netutils normaliz nsi ntdll ole32
oleacc oleaut32 opengl32 powrprof profapi propsys psapi rpcrt4 rstrtmgr samcli sechost secur32 setupapi shcore shell32 shlwapi
srvcli sspicli tdh twinapi.appcore ucrtbase uiautomationcore urlmon user32 userenv usp10 uxtheme version wevtapi
windows.storage windowscodecs winhttp wininet winmm winnsi winspool.drv wintrust wldap32 ws2_32 wsock32 wtsapi32 xinput1_4
  `
    .split(/\s+/)
    .filter((name) => name !== "")
    .map((name) => (/\.(dll|drv)$/.test(name) ? name : `${name}.dll`)),
);
