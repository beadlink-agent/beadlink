# 存真记忆服务 —— 便携启动器（换设备也能跑）
# 用法：powershell -NoProfile -ExecutionPolicy Bypass -File .\deploy\启动.ps1 [-Port 8890]
param([int]$Port = 8890, [string]$Backend = 'core')

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path      # ...\存真\deploy
$root = Split-Path -Parent $here                              # ...\存真

# ---- 找 Python：venv > 环境变量 > PATH > 常见安装位置 ----
function Find-Python {
    $cands = @()
    $cands += (Join-Path $here '.venv\Scripts\python.exe')
    if ($env:CUNZHEN_PYTHON) { $cands += $env:CUNZHEN_PYTHON }
    $cands += 'python'
    $cands += 'python3'
    $cands += (Join-Path $env:USERPROFILE '.dsh\dsh-runtimes\dsh-primary-runtime\dependencies\python\python.exe')
    $cands += (Join-Path $env:LOCALAPPDATA 'Programs\Python\Python312\python.exe')
    $cands += (Join-Path $env:LOCALAPPDATA 'Programs\Python\Python311\python.exe')
    foreach ($c in $cands) {
        if (-not $c) { continue }
        try {
            $v = & $c -c "import sys;print('%d.%d'%sys.version_info[:2])" 2>$null
            if ($v -match '^\d+\.\d+$') { return @{ Path = $c; Version = $v } }
        } catch { }
    }
    return $null
}

$found = Find-Python
if (-not $found) { throw "找不到 Python。装 3.11+ 后重跑，或设 CUNZHEN_PYTHON 指向 python.exe，或先跑 一键部署.ps1" }
$py = $found.Path
Write-Output ("python: {0} ({1})" -f $py, $found.Version)

$env:PYTHONIOENCODING = 'utf-8'

# ---- 数据目录 ----
$data = Join-Path $root 'neurons\data'
if (-not (Test-Path $data)) { New-Item -ItemType Directory -Path $data | Out-Null }

# ---- 密钥：环境变量 > deploy\key.txt > 常见位置 ----
$keyFile = Join-Path $here 'key.txt'
if (-not $env:DBMT_OPENAI_KEY) {
    if (Test-Path $keyFile) {
        $k = (Get-Content $keyFile -Raw).Trim()
        if ($k -and -not $k.StartsWith('#')) { $env:DBMT_OPENAI_KEY = $k }
    } elseif (Test-Path "$env:USERPROFILE\.dsh\qwen-key.txt") {
        $env:DBMT_OPENAI_KEY = (Get-Content "$env:USERPROFILE\.dsh\qwen-key.txt" -Raw).Trim()
    }
}
if ($env:DBMT_OPENAI_KEY) {
    $env:DBMT_OPENAI_BASE = 'https://dashscope.aliyuncs.com/compatible-mode/v1'
    $env:DBMT_OPENAI_MODEL = 'qwen-flash'
    $env:DBMT_BACKEND_EASY = 'forward'; $env:DBMT_BACKEND_NORMAL = 'forward'; $env:DBMT_BACKEND_HARD = 'forward'
    $env:DBMT_MODEL_EASY = 'qwen-flash'; $env:DBMT_MODEL_NORMAL = 'qwen-flash'; $env:DBMT_MODEL_HARD = 'qwen-flash'
    $env:DBMT_EXTRACT_MODEL = 'qwen-flash'; $env:DBMT_EXTRACT_TIER = 'cloud'
} else {
    Write-Output "提示：没有密钥，抽取会失败（只读召回仍可用）。把 key 写进 deploy\key.txt 或设 DBMT_OPENAI_KEY。"
}

# ---- 向量：默认本机 ollama bge-m3；没装 ollama 就设 CUNZHEN_EMBED=dashscope ----
$env:DBMT_EMBED_PROVIDER = if ($env:CUNZHEN_EMBED) { $env:CUNZHEN_EMBED } else { 'ollama' }
$env:DBMT_EMBED_MODEL = if ($env:CUNZHEN_EMBED_MODEL) { $env:CUNZHEN_EMBED_MODEL } else { 'bge-m3' }
$env:DBMT_EMBED_BASE = 'https://dashscope.aliyuncs.com/compatible-mode/v1'
$env:DBMT_EMBED_CLOUD_MODEL = 'text-embedding-v4'
if (-not $env:DBMT_EMBED_KEY -and $env:DBMT_OPENAI_KEY) { $env:DBMT_EMBED_KEY = $env:DBMT_OPENAI_KEY }

# ---- 起服务 ----
$listening = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
if ($listening) {
    Write-Output ("端口 {0} 已被占用（pid={1}），直接复用 http://127.0.0.1:{0}" -f $Port, $listening[0].OwningProcess)
    return
}
Start-Process -FilePath $py -ArgumentList @('server.py', '--port', "$Port", '--backend', $Backend) `
    -WorkingDirectory (Join-Path $root 'neurons') -WindowStyle Hidden `
    -RedirectStandardOutput (Join-Path $data 'server_out.log') `
    -RedirectStandardError  (Join-Path $data 'server_err.log')
Start-Sleep -Seconds 3

try {
    $s = Invoke-RestMethod "http://127.0.0.1:$Port/api/stats" -TimeoutSec 10
    Write-Output ("已启动：http://127.0.0.1:{0}  neurons={1} superseded={2} queue={3}" -f $Port, $s.neurons, $s.superseded, $s.queue)
} catch {
    Write-Output "服务起了但 /api/stats 没通，去看 data\server_err.log"
}
