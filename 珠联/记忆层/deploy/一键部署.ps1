# 存真 —— 一键部署（换新机器就跑这一个）
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File .\deploy\一键部署.ps1 [-Port 8890] [-SkipRegress]
param([int]$Port = 8890, [switch]$SkipRegress)

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here

function Step($t) { Write-Output ""; Write-Output "=== $t ===" }

Step "1/6 检查 Python"
$cands = @((Join-Path $here '.venv\Scripts\python.exe'), $env:CUNZHEN_PYTHON, 'python', 'python3',
           (Join-Path $env:USERPROFILE '.dsh\dsh-runtimes\dsh-primary-runtime\dependencies\python\python.exe'),
           (Join-Path $env:LOCALAPPDATA 'Programs\Python\Python312\python.exe'),
           (Join-Path $env:LOCALAPPDATA 'Programs\Python\Python311\python.exe'))
$py = $null; $ver = $null
foreach ($c in $cands) {
    if (-not $c) { continue }
    try { $v = & $c -c "import sys;print('%d.%d'%sys.version_info[:2])" 2>$null } catch { $v = $null }
    if ($v -match '^\d+\.\d+$') { $py = $c; $ver = $v; break }
}
if (-not $ver) { throw "没找到 Python。装 3.11+ 后重跑，或设 CUNZHEN_PYTHON 指向 python.exe" }
$major, $minor = ($ver -split '\.')
if ([int]$major -lt 3 -or ([int]$major -eq 3 -and [int]$minor -lt 11)) { throw "Python 版本太低：$ver（要 3.11+）" }
Write-Output "python $ver"

Step "2/6 建虚拟环境并装依赖"
$venv = Join-Path $here '.venv'
$vpy = Join-Path $venv 'Scripts\python.exe'
if (-not (Test-Path $vpy)) { & $py -m venv $venv }
& $vpy -m pip install --disable-pip-version-check -q -r (Join-Path $here '依赖.txt')
Write-Output ("venv: " + $vpy)

Step "3/6 数据目录与库"
$data = Join-Path $root 'neurons\data'
if (-not (Test-Path $data)) { New-Item -ItemType Directory -Path $data | Out-Null }
$db = Join-Path $data 'memory.db'
if (-not (Test-Path $db)) {
    & $vpy -c "import sqlite3,sys;s=open(r'$(Join-Path $here '架构.sql')',encoding='utf-8').read();c=sqlite3.connect(r'$db');c.executescript(s);c.commit();print('建了空库')"
    Write-Output "空库建好了。要迁数据就把旧机器的 data\memory.db 覆盖过来。"
} else {
    $size = (Get-Item $db).Length
    Write-Output ("沿用已有库：{0:N0} 字节" -f $size)
}

Step "4/6 密钥"
$keyFile = Join-Path $here 'key.txt'
if (-not (Test-Path $keyFile)) {
    Set-Content -Path $keyFile -Value '# 把百炼(dashscope)的 API key 粘到下一行，只放 key 本身' -Encoding utf8
    Write-Output "已生成模板 deploy\key.txt —— 请把 key 粘进去（或设环境变量 DBMT_OPENAI_KEY）"
} else { Write-Output "已有 deploy\key.txt" }

Step "5/6 启动服务"
& (Join-Path $here '启动.ps1') -Port $Port

Step "6/6 体检"
Start-Sleep -Seconds 2
$env:PYTHONIOENCODING = 'utf-8'
Write-Output "--- 库体检（应为 重复槽0 / 空向量0 / integrity ok） ---"
& $vpy (Join-Path $root 'tools\memq.py') dupes
if (-not $SkipRegress) {
    Write-Output "--- 召回回归（25 题，低于 18 会退出码 1） ---"
    & $vpy (Join-Path $root 'tools\mem_regress.py')
}
Write-Output ""
Write-Output "完成。服务地址 http://127.0.0.1:$Port ，日志在 data\server_out.log / server_err.log"
Write-Output "接到 DSH 上：把 dsh-memory 插件的 baseUrl 指到 http://127.0.0.1:$Port ，recall 的 mode 设 turn。"
