# Build 璧合 and put the icon into it.
# Order matters: cargo overwrites the exe, so the icon has to be embedded after
# every build. Without this step the exe shows Windows' generic program icon
# (this machine has no resource compiler, so embedding happens via UpdateResource).
# Usage: powershell -File build.ps1            (release build + install to bin\)
#        powershell -File build.ps1 -NoInstall (build only)
param([switch]$NoInstall)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
# cargo 按当前目录找 Cargo.toml：从别处调用这个脚本就会报
# "could not find Cargo.toml"。先把工作目录钉在项目根，别依赖调用者的 pwd。
Set-Location $root
# 构建产物放到纯 ASCII 路径：仓库目录现在是 beadlink\璧合（中文），在这个路径下 target 里
# 的 gcc/dlltool 编 ring 会直接崩（0xc0000409 / 路径乱码）。所以固定 CARGO_TARGET_DIR，
# 别再靠临时设环境变量。
$env:CARGO_TARGET_DIR = 'C:\bihe-target'
$targetDir = $env:CARGO_TARGET_DIR
$exe = Join-Path $targetDir 'release\bihe.exe'
$bin = Join-Path $root 'bin\bihe.exe'
$ico = 'C:\Users\xiaoa\DeepSeek Bot\assets\icons\beadlink.ico'
$embed = 'C:\Users\xiaoa\DeepSeek Bot\tools\embed-icon.ps1'

# dlltool 在 gnu 工具链的 self-contained 目录里，不在 PATH 上。
# 在已有 target\ 缓存的目录里编不会碰到它，但「从零恢复」时链接会报
# error calling dlltool: program not found——把那个目录加进 PATH 才编得动。
# 有的环境（例如被沙箱清过变量的子进程）里 $env:USERPROFILE 是空的，
# 直接拼路径会报 Join-Path: argument is null；用系统 API 兜底拿用户目录。
$home_dir = $env:USERPROFILE
if ([string]::IsNullOrEmpty($home_dir)) { $home_dir = [Environment]::GetFolderPath('UserProfile') }
$sc = Join-Path $home_dir '.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained'
if (Test-Path (Join-Path $sc 'dlltool.exe')) {
    # 必须追加到 PATH 末尾，不能前置：self-contained 里那个 x86_64-w64-mingw32-gcc.exe
    # 只是个包装器，放在前面会盖住 WinGet 装的真 mingw（WinLibs UCRT），链接时
    # 找不到 crt2.o / crtbegin.o / -lbcrypt，报 "ld: cannot find crt2.o"。
    $env:PATH = $env:PATH + ';' + $sc
}

# No MSVC linker on this machine: the gnu toolchain is the one that links.
# 注意：cargo 只看文件修改时间。源码的 mtime 若比 $targetDir\release\bihe.exe 还早
# （复制、还原、检出保留旧时间戳时会发生），它会报 Finished in 0.5s 什么都不编，
# 于是「改了代码但行为没变」。遇到这种情况先把 src\*.rs 的时间戳刷成现在再编：
#   Get-ChildItem src\*.rs | ForEach-Object { $_.LastWriteTime = Get-Date }
$cargo = Join-Path $home_dir '.cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) { $cargo = 'cargo' }
& $cargo +stable-x86_64-pc-windows-gnu build --release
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
