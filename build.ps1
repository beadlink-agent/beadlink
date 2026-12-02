# Build 璧合 and put the icon into it.
# Order matters: cargo overwrites the exe, so the icon has to be embedded after
# every build. Without this step the exe shows Windows' generic program icon
# (this machine has no resource compiler, so embedding happens via UpdateResource).
# Usage: powershell -File build.ps1            (release build + install to bin\)
#        powershell -File build.ps1 -NoInstall (build only)
param([switch]$NoInstall)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $root 'target\release\bihe.exe'
$bin = Join-Path $root 'bin\bihe.exe'
$ico = 'C:\Users\xiaoa\DeepSeek Bot\assets\icons\beadlink.ico'
$embed = 'C:\Users\xiaoa\DeepSeek Bot\tools\embed-icon.ps1'

# No MSVC linker on this machine: the gnu toolchain is the one that links.
& "$env:USERPROFILE\.cargo\bin\cargo.exe" +stable-x86_64-pc-windows-gnu build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

if (-not (Test-Path $exe)) { throw "missing $exe" }

if (Test-Path $ico) {
    if (Get-Process bihe -ErrorAction SilentlyContinue) {
        Write-Output 'bihe.exe is running: icon embedded in target only, bin\ not replaced'
        & powershell -NoProfile -ExecutionPolicy Bypass -File $embed -Exe $exe -Ico $ico
        exit 0
    }
    & powershell -NoProfile -ExecutionPolicy Bypass -File $embed -Exe $exe -Ico $ico
}

if (-not $NoInstall) {
    Copy-Item $exe $bin -Force
    Write-Output "installed $bin"
}
