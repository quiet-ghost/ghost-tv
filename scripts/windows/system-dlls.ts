/**
 * The DLLs a clean Windows 10 (1809 or later) has in System32, which a shipped program may import
 * without carrying them; with `api-ms-win-*` and `ext-ms-win-*` (API sets). Anything else a shipped
 * `.exe` or `.dll` imports must be beside it, or the build fails (build.ts). The Visual C++ runtime
 * isn't here: it ships beside what needs it.
 */
export const WINDOWS_DLLS: ReadonlySet<string> = new Set(
  `
advapi32 avrt bcrypt bcryptprimitives cfgmgr32 comctl32 comdlg32 crypt32 cryptbase cryptnet d2d1 d3d10warp d3d11 d3d12 d3d9
d3dcompiler_47 dbghelp dcomp dnsapi dwmapi dwrite dxgi dxva2 evr gdi32 gdiplus glu32 hid imagehlp imm32 iphlpapi kernel32
kernelbase ksuser mf mfplat mfreadwrite mmdevapi mpr msacm32 msctf msimg32 msvcp_win msvcrt mswsock ncrypt netapi32 normaliz
ntdll ole32 oleacc oleaut32 opengl32 powrprof propsys psapi rpcrt4 secur32 setupapi shcore shell32 shlwapi sspicli ucrtbase
userenv user32 usp10 uxtheme version winhttp wininet winmm winspool.drv wintrust wldap32 ws2_32 wtsapi32 xinput1_4
  `
    .split(/\s+/)
    .filter((name) => name !== "")
    .map((name) => (name.includes(".") ? name : `${name}.dll`)),
);
