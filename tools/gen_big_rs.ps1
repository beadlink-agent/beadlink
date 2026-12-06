# 生成固定的大文件基准。固定内容、固定行数：换文件量出来的数就没法比。
# 用法：
#   powershell -File tools\gen_big_rs.ps1                      # 四种形态轮换的 2 万行（896KB）
#   powershell -File tools\gen_big_rs.ps1 -LineChars 20 -Out tmp\perf-narrow.rs
#   powershell -File tools\gen_big_rs.ps1 -LineChars 100 -Out tmp\perf-wide.rs
# LineChars 那条路只用来做「行数相同、字节差五倍」的对照：逐行按固定字母表补到指定宽度，
# 字符集固定、不用随机，两份文件除了行长以外没有别的差别。
param(
    [int]$Lines = 20000,
    [string]$Out = "",
    [int]$LineChars = 0
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if ([string]::IsNullOrEmpty($Out)) { $Out = Join-Path $root 'tmp\perf-20k.rs' }
$dir = Split-Path -Parent $Out
if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }

$sb = New-Object System.Text.StringBuilder

if ($LineChars -gt 0) {
    # 对照用：每行就是把固定字母表重复到指定宽度 + 一个换行。
    # 字母表只用 ASCII 字母数字与下划线，避免多字节字符把「字节数」这条变量搅混。
    $alphabet = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_'
    $one = New-Object System.Text.StringBuilder
    while ($one.Length -lt $LineChars) { [void]$one.Append($alphabet) }
    $line = $one.ToString().Substring(0, $LineChars)
    for ($i = 0; $i -lt $Lines; $i++) { [void]$sb.AppendLine($line) }
} else {
    [void]$sb.AppendLine('// 基准文件：由 tools\gen_big_rs.ps1 生成，内容固定，不要手改。')
    [void]$sb.AppendLine('use std::collections::HashMap;')
    $i = 0
    while ($i -lt $Lines) {
        # 四种形态轮着来：声明、带字符串的调用、数字密集的算术、注释行。
        # 目的是让高亮分词器每一条分支都被走到，而不是一片同质的文本。
        switch ($i % 4) {
            0 { [void]$sb.AppendLine("pub fn step_$i(input: &str, count: usize) -> usize {") }
            1 { [void]$sb.AppendLine("    let label = `"step_$i`"; let n = $i + count * 3; // 第 $i 行") }
            2 { [void]$sb.AppendLine("    if input.len() > $i { return n + 17; }") }
            3 { [void]$sb.AppendLine('}') }
        }
        $i++
    }
    [void]$sb.AppendLine('// end of benchmark file')
}

[IO.File]::WriteAllText($Out, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))
$bytes = (Get-Item $Out).Length
$realLines = (Get-Content $Out | Measure-Object -Line).Lines
Write-Output "wrote $Out  bytes=$bytes  lines=$realLines"
