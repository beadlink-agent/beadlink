# 生成一个固定的「大文件」基准，用来量璧合在长文件下的表现。
# 固定内容、固定行数：每次换一个文件，量出来的数就没法比。
# 用法：powershell -File tools\gen_big_rs.ps1 [-Lines 20000] [-Out tmp\perf-20k.rs]
param(
    [int]$Lines = 20000,
    [string]$Out = ""
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if ([string]::IsNullOrEmpty($Out)) { $Out = Join-Path $root 'tmp\perf-20k.rs' }
$dir = Split-Path -Parent $Out
if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }

$sb = New-Object System.Text.StringBuilder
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

[IO.File]::WriteAllText($Out, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))
$bytes = (Get-Item $Out).Length
$realLines = (Get-Content $Out | Measure-Object -Line).Lines
Write-Output "wrote $Out  bytes=$bytes  lines=$realLines"
