#requires -Version 7
<#
Builds the Windows Blood player from Blood's LLVM IR and the lab's C sources.
Needs LLVM (clang, lld-link) and the Visual Studio C++ Build Tools. Installs nothing.

    pwsh -File build.ps1 -Seed <emit.sh output> -OutDir <new or empty folder>

The output folder includes libmpv-2.dll for testing only; remove it before sharing the folder.
#>
param(
    [Parameter(Mandatory)][string]$Seed,
    [Parameter(Mandatory)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-StrictMode -Version 3.0

$mpvUrl = 'https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip'
$mpvZipHash = '8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce'
$mpvDllHash = '94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4'
$target = 'x86_64-pc-windows-msvc'
$notices = 'LICENSE', 'THIRD-PARTY-NOTICES.md', 'UNICODE-LICENSE.txt'

function Assert-Hash([string]$Path, [string]$Expected) {
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($actual -ne $Expected) {
        throw "build: $Path has SHA-256 $actual, expected $Expected. Nothing was built; do not use this file."
    }
}

function Invoke-Clang([string]$What, [string[]]$Arguments) {
    & $clang @Arguments
    if ($LASTEXITCODE -ne 0) { throw "build: $What failed (clang exit $LASTEXITCODE); see the errors above." }
}

# lld drops /dependentloadflag without an error when no load configuration is linked in.
function Get-DependentLoadFlags([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $coff = [BitConverter]::ToInt32($bytes, 0x3C) + 4
    $sectionCount = [BitConverter]::ToUInt16($bytes, $coff + 2)
    $optional = $coff + 20
    $sections = $optional + [BitConverter]::ToUInt16($bytes, $coff + 16)
    # Data directory 10 of a PE32+ image is the load configuration.
    $rva = [BitConverter]::ToUInt32($bytes, $optional + 112 + 10 * 8)
    if ($rva -eq 0) { return 0 }
    for ($i = 0; $i -lt $sectionCount; $i++) {
        $header = $sections + 40 * $i
        $start = [BitConverter]::ToUInt32($bytes, $header + 12)
        $size = [BitConverter]::ToUInt32($bytes, $header + 16)
        if ($rva -ge $start -and $rva -lt $start + $size) {
            $offset = [BitConverter]::ToUInt32($bytes, $header + 20) + ($rva - $start)
            return [BitConverter]::ToUInt16($bytes, $offset + 78)
        }
    }
    return 0
}

$Seed = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Seed)
$OutDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutDir)
$lab = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent (Split-Path -Parent $lab)
$ir = Join-Path $Seed 'ir'
$manifestPath = Join-Path $ir 'MANIFEST.txt'
$fixture = Join-Path $Seed 'fixture.mp4'
$noticeDir = Join-Path $Seed 'notices/blood'
$sources = (Join-Path $lab 'mpv_client.c'), (Join-Path $lab 'profile.c'), (Join-Path $PSScriptRoot 'host.c')
$playCmd = Join-Path $PSScriptRoot 'Play.cmd'
$copies = @(
    $fixture
    Join-Path $PSScriptRoot 'README.md'
    Join-Path $repo 'LICENSE'
    Join-Path $lab 'DEMO-CREDITS.md'
    Join-Path $lab 'LICENSE.opencode-rune'
)
# Named one by one, so nothing else in the seed reaches the package.
$demoMedia = @(foreach ($i in 0..11) {
        Join-Path $Seed "offline/cover-$i.bgra"
        Join-Path $Seed "offline/scene-$i.mp4"
    })

$required = @($manifestPath, $playCmd) + $sources + $copies + $demoMedia + @($notices | ForEach-Object { Join-Path $noticeDir $_ })
foreach ($path in $required) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "build: $path is missing. Check -Seed and that the checkout is complete."
    }
}
if ((Test-Path -LiteralPath $OutDir) -and
    (-not (Test-Path -LiteralPath $OutDir -PathType Container) -or (Get-ChildItem -LiteralPath $OutDir -Force))) {
    throw "build: $OutDir is not an empty folder. Name a new one so nothing is overwritten."
}

$manifest = @(Get-Content -LiteralPath $manifestPath)
if ($manifest -notcontains "target: $target") {
    throw "build: $manifestPath was not emitted for $target. Emit the IR again for that target."
}
$cflagsLine = @($manifest -like 'cflags: *')
if ($cflagsLine.Count -ne 1) { throw "build: $manifestPath has no single cflags line." }
$irFlags = @($cflagsLine[0].Substring(8) -split '\s+' | Where-Object { $_ })
$shards = @(foreach ($line in $manifest) {
        if ($line -match '^([0-9]{4}-[^ /\\]+\.ll) ([0-9]+) ') {
            $name = $Matches[1]
            $size = [long]$Matches[2]
            $file = Get-Item -LiteralPath (Join-Path $ir $name)
            if ($file.Length -ne $size) {
                throw "build: $name is $($file.Length) bytes, the manifest says $size. Fetch the seed again."
            }
            $name
        }
    })
if (-not $shards) { throw "build: $manifestPath lists no IR shards." }

# Resolved before the Visual Studio shell, which can put its own clang first on PATH.
$found = Get-Command clang.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
$clang = if ($found) { $found.Source } else { Join-Path $env:ProgramFiles 'LLVM\bin\clang.exe' }
if (-not (Test-Path -LiteralPath $clang)) { throw 'build: clang.exe not found. Install LLVM or add it to PATH.' }

if (-not ($env:VCToolsInstallDir -and $env:WindowsSdkDir)) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = if (Test-Path -LiteralPath $vswhere) {
        & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    }
    if (-not $vs) {
        throw 'build: Visual Studio C++ Build Tools not found. Install them or use a Developer PowerShell.'
    }
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
}

$work = Join-Path ([IO.Path]::GetTempPath()) "blood-build-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $work | Out-Null
try {
    $mpvZip = Join-Path $work 'libmpv.zip'
    $mpv = Join-Path $work 'libmpv'
    $obj = Join-Path $work 'obj'
    New-Item -ItemType Directory -Path $obj | Out-Null

    Invoke-WebRequest -Uri $mpvUrl -OutFile $mpvZip -MaximumRetryCount 3 -RetryIntervalSec 5
    Assert-Hash $mpvZip $mpvZipHash
    Expand-Archive -LiteralPath $mpvZip -DestinationPath $mpv
    $dll = Join-Path $mpv 'libmpv-2.dll'
    Assert-Hash $dll $mpvDllHash
    # A MinGW import library, which lld-link reads under either name.
    $importLib = Join-Path $work 'mpv.lib'
    Copy-Item -LiteralPath (Join-Path $mpv 'libmpv.dll.a') -Destination $importLib

    $objects = [Collections.Generic.List[string]]::new()
    # The manifest's flags keep paths relative to the IR folder.
    Push-Location -LiteralPath $ir
    try {
        foreach ($shard in $shards) {
            $out = Join-Path $obj "$shard.obj"
            Invoke-Clang "compiling $shard" (@('-c') + $irFlags + @($shard, '-o', $out))
            $objects.Add($out)
        }
    } finally {
        Pop-Location
    }

    $cFlags = @(
        '-std=c17', '-Wall', '-Wextra', '-Werror', '-O3', '-march=x86-64-v3',
        '-fms-runtime-lib=dll', "--target=$target",
        # The C runtime marks standard functions as deprecated, which -Werror would reject.
        '-D_CRT_SECURE_NO_WARNINGS',
        "-I$(Join-Path $mpv 'include')"
    )
    foreach ($source in $sources) {
        $out = Join-Path $obj "$([IO.Path]::GetFileNameWithoutExtension($source)).obj"
        Invoke-Clang "compiling $source" (@('-c') + $cFlags + @($source, '-o', $out))
        $objects.Add($out)
    }

    $exe = Join-Path $work 'BloodPlayer.exe'
    $linkFlags = @(
        "--target=$target", '-fms-runtime-lib=dll', '-fuse-ld=lld',
        '-Wl,/Brepro', '-Wl,/NODEFAULTLIB:libcmt', '-Wl,/STACK:8388608',
        '-Wl,/OPT:REF', '-Wl,/OPT:SAFEICF', '-Wl,/DEBUG:NONE',
        # Load DLLs from the program's folder and System32 only, never from PATH.
        '-Wl,/dependentloadflag:0xA00'
    )
    $libs = @(
        '-lkernel32', '-luser32', '-lgdi32', '-lsynchronization', '-lbcrypt', '-lws2_32',
        '-limm32', '-lusp10', '-lole32', '-loleaut32', '-loleacc', '-luuid',
        '-llegacy_stdio_definitions', '-lmsvcrt', '-lucrt', '-lvcruntime'
    )
    Invoke-Clang 'linking BloodPlayer.exe' ($linkFlags + @('-o', $exe) + $objects + @($importLib) + $libs)
    $loadFlags = Get-DependentLoadFlags $exe
    if ($loadFlags -ne 0xA00) {
        throw "build: BloodPlayer.exe has DependentLoadFlags $loadFlags, expected 2560, so it could load DLLs from PATH."
    }

    $outNotices = Join-Path $OutDir 'notices/blood'
    New-Item -ItemType Directory -Path $outNotices -Force | Out-Null
    foreach ($path in @($exe, $dll, (Join-Path $mpv 'LICENSE.LGPL')) + $copies) {
        Copy-Item -LiteralPath $path -Destination $OutDir
    }
    $outOffline = Join-Path $OutDir 'offline'
    New-Item -ItemType Directory -Path $outOffline | Out-Null
    foreach ($path in $demoMedia) {
        Copy-Item -LiteralPath $path -Destination $outOffline
    }
    # git stores LF, but cmd.exe can miss labels in an LF batch file.
    $batch = [IO.File]::ReadAllText($playCmd) -replace "`r?`n", "`r`n"
    [IO.File]::WriteAllText((Join-Path $OutDir 'Play.cmd'), $batch, [Text.Encoding]::ASCII)
    foreach ($notice in $notices) {
        Copy-Item -LiteralPath (Join-Path $noticeDir $notice) -Destination $outNotices
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Continue
}
Write-Output "build: ready in $OutDir"
