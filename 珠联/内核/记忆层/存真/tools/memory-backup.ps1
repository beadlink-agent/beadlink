# backup my memory files into the mCloud sync disk
# usage: powershell -NoProfile -ExecutionPolicy Bypass -File tools\memory-backup.ps1
# silent on success; prints one line on failure

$ErrorActionPreference = 'Stop'
$cloud = 'C:\移动云盘挂载\18275683854\小满记忆'
$stamp = Get-Date -Format 'yyyyMMdd-HHmm'
$day = Get-Date -Format 'yyyyMMdd'

$files = @(
    @{ src = 'C:\Users\xiaoa\.dsh\digital-life-core\organs\kv\memory.json'; name = 'memory.json' },
    @{ src = 'C:\Users\xiaoa\.dsh\mem-vectors.json'; name = 'mem-vectors.json' },
    @{ src = 'C:\Users\xiaoa\.dsh\mem-pulled.json'; name = 'mem-pulled.json' },
    @{ src = 'C:\Users\xiaoa\DeepSeek Bot\projects\products\beadlink\珠联\内核\记忆层\存真\neurons\data\memory.db'; name = 'memory.db' }
)

try {
    if (-not (Test-Path $cloud)) { New-Item -ItemType Directory -Path $cloud -Force | Out-Null }
    $hist = Join-Path $cloud 'history'
    if (-not (Test-Path $hist)) { New-Item -ItemType Directory -Path $hist -Force | Out-Null }

    $copied = 0
    foreach ($f in $files) {
        if (-not (Test-Path $f.src)) { continue }
        Copy-Item $f.src (Join-Path $cloud $f.name) -Force
        $copied++
    }

    # 22T on the cloud disk: keep every daily snapshot, no cleanup
    $snap = Join-Path $hist $day
    if (-not (Test-Path $snap)) { New-Item -ItemType Directory -Path $snap -Force | Out-Null }
    foreach ($f in $files) {
        if (Test-Path $f.src) { Copy-Item $f.src (Join-Path $snap $f.name) -Force }
    }

    Set-Content -Path (Join-Path $cloud 'last-backup.txt') -Value ("{0} copied={1}" -f $stamp, $copied) -Encoding utf8
}
catch {
    Write-Output ("backup failed: " + $_.Exception.Message)
}
