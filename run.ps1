<#
.SYNOPSIS
    一键构建并启动 Cabin。
.DESCRIPTION
    结束正在运行的 cabin.exe（否则 target 产物被锁、构建会失败），
    然后构建 app 包并在后台启动。首次构建会由 app/build.rs 准备
    Windows App SDK 运行时（约 170 MB，走 nuget.azure.cn 镜像）。
.PARAMETER Release
    用 release 配置构建，默认 debug。
.EXAMPLE
    ./run.ps1
.EXAMPLE
    ./run.ps1 -Release
#>
[CmdletBinding()]
param(
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
# 双击「使用 PowerShell 运行」时脚本处于文件模式，$PSScriptRoot 可用；
# 兼容 Windows PowerShell 5.1 与 pwsh 7，不写 #Requires 以免旧 shell 直接拒绝执行。
$root = if ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
Set-Location $root

$config = if ($Release) { 'release' } else { 'debug' }

# 运行中的实例会锁住 target 下的 exe 和 DLL，构建前先收掉，不然 cargo 会在链接阶段报错。
$running = @(Get-Process -Name cabin -ErrorAction SilentlyContinue)
if ($running.Count -gt 0) {
    Write-Host "[cabin] 结束正在运行的 $($running.Count) 个实例以释放构建产物" -ForegroundColor DarkYellow
    $running | Stop-Process -Force
    $running | Wait-Process -ErrorAction SilentlyContinue
}

Write-Host "[cabin] cargo build -p cabin$(if ($Release) { ' --release' })" -ForegroundColor Cyan
$sw = [System.Diagnostics.Stopwatch]::StartNew()
if ($Release) {
    cargo build -p cabin --release
} else {
    cargo build -p cabin
}
if ($LASTEXITCODE -ne 0) {
    throw "构建失败（cargo exit $LASTEXITCODE）"
}
$sw.Stop()

$exe = Join-Path $root "target/$config/cabin.exe"
if (-not (Test-Path $exe)) {
    throw "构建成功但找不到 $exe"
}

# 工作目录必须与 exe 同目录：self-contained 的 Microsoft.*.dll 靠 exe 所在目录解析。
# debug 产物是 console 子系统（保留 panic 输出），直接启动会多弹一个黑色控制台窗口；
# 用 SW_HIDE 让它以隐藏状态创建，release 产物本来就是 windows 子系统，此参数无影响。
$proc = Start-Process -FilePath $exe -WorkingDirectory (Split-Path $exe) -WindowStyle Hidden -PassThru
# 原生初始化崩溃可能发生在 Rust 写入日志之前，保留完整的 Windows 退出码便于查事件日志。
Start-Sleep -Milliseconds 1500
if ($proc.HasExited) {
    $exitCode = '0x{0:X8}' -f $proc.ExitCode
    throw "程序启动后立即退出（$exitCode）。请查看 Windows 事件查看器的「Windows 日志 → 应用程序」中 cabin.exe 的错误。"
}
Write-Host ("[cabin] 构建耗时 {0:N1}s，已启动 {1}" -f $sw.Elapsed.TotalSeconds, $exe) -ForegroundColor Green
