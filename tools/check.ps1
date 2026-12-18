<#
.SYNOPSIS
    本地质量门槛：check / test / clippy（可选 fmt），并与已知基线比对。
.DESCRIPTION
    步骤：

      1. cargo check -p cabin
      2. cargo test --workspace --exclude cabin-shell-win
         （cabin-shell-win 整套并行测试在 Win10 上会以 0xC0000005 退出，默认排除；
          要跑它请显式加 -IncludeShellWin；串行方式
          cargo test -p cabin-shell-win -- --test-threads=1 可跑通，CI 即此模式并跳过两条环境用例）
      3. cargo clippy --workspace --message-format short
         统计警告数并与基线比对（基线为 0，超出即失败）。
      4. -Format 时额外跑 cargo fmt --check，只报告漂移量，不改文件。

    不做的事：不改断言、不加 #[ignore]、不跑一次性 cargo fmt 覆盖全仓库。
.PARAMETER IncludeShellWin
    测试时不再排除 cabin-shell-win。该 crate 的失败由环境问题引起时请照实报告。
.PARAMETER Format
    额外跑 cargo fmt --check（只输出结果，不格式化）。
.PARAMETER ClippyBaseline
    已知的 clippy 警告基线，默认 0（2026-12-17 在 Win10 19045 / Rust 1.100 清零；历史基线 31）。
.EXAMPLE
    ./tools/check.ps1
.EXAMPLE
    ./tools/check.ps1 -Format -ClippyBaseline 0
#>
[CmdletBinding()]
param(
    [switch]$IncludeShellWin,
    [switch]$Format,
    [int]$ClippyBaseline = 0
)

$ErrorActionPreference = 'Stop'
$root = if ($PSScriptRoot) {
    (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
} else {
    (Get-Location).Path
}
Set-Location $root

function Invoke-Step {
    param(
        [string]$Title,
        [scriptblock]$Body
    )
    Write-Host "[check] $Title" -ForegroundColor Cyan
    & $Body
}

function Assert-Exit {
    param([string]$What, [int]$Code = $LASTEXITCODE)
    if ($Code -ne 0) {
        throw "$What 失败（cargo exit $Code）"
    }
}

# PS 5.1 会把原生命令写到 stderr 的普通进度行也变成 ErrorRecord；在 Stop 下直接终止脚本，
# 直接展示则带「所在位置 / CategoryInfo」噪声。这里统一把两路输出取 ToString() 还原成
# 单行原文（与 PowerShell 7 一致），同时用 Continue 避免脚本被 stderr 打断，退出码仍由
# $LASTEXITCODE 显式检查。
function Invoke-Cargo {
    param(
        [string[]]$CargoArgs,
        [string]$LogPath = ''
    )
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        if ($LogPath) {
            & cargo @CargoArgs 2>&1 |
                ForEach-Object { $_.ToString() } |
                Tee-Object -FilePath $LogPath |
                Out-Host
        } else {
            & cargo @CargoArgs 2>&1 |
                ForEach-Object { $_.ToString() } |
                Out-Host
        }
        return $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
}

# 1) 快速类型检查：先挡编译错误，比整套测试便宜。
Invoke-Step 'cargo check -p cabin' {
    $code = Invoke-Cargo -CargoArgs @('check', '-p', 'cabin')
    Assert-Exit 'cargo check -p cabin' $code
}

# 2) 单测。默认排除 shell-win：它的失败是环境问题，不是本仓库的回归。
Invoke-Step 'cargo test' {
    $cargoArgs = @('test', '--workspace')
    if (-not $IncludeShellWin) {
        $cargoArgs += @('--exclude', 'cabin-shell-win')
    }
    $code = Invoke-Cargo -CargoArgs $cargoArgs
    Assert-Exit 'cargo test' $code
}

# 3) clippy：统计警告数并与基线（默认 0）比对；超出基线直接失败。
Invoke-Step 'cargo clippy --workspace --message-format short' {
    $log = Join-Path ([System.IO.Path]::GetTempPath()) 'cabin-clippy.log'
    Write-Host "[check] clippy 日志：$log" -ForegroundColor DarkGray
    $code = Invoke-Cargo -CargoArgs @('clippy', '--workspace', '--message-format', 'short') -LogPath $log
    Assert-Exit 'cargo clippy --workspace' $code
    # `--message-format short` 的每条诊断都是 `path:line:col: warning: …`；cargo 自己的
    # 汇总行（`… generated N warnings`）要排除，否则一条汇总会多算一条。
    $warnings = @(
        Select-String -Path $log -Pattern ': warning: ' |
            Where-Object { $_.Line -notmatch 'generated \d+ warnings?' }
    ).Count
    if ($warnings -eq 0) {
        Write-Host '[check] clippy 计到 0 条警告：可能 cargo 输出格式已变、pattern 失效，请人工核对上面的日志' -ForegroundColor Yellow
    }
    if ($warnings -gt $ClippyBaseline) {
        throw "[check] clippy 警告 $warnings 条，高于基线 $ClippyBaseline（见上方日志）"
    } elseif ($warnings -lt $ClippyBaseline) {
        Write-Host "[check] clippy 警告 $warnings 条，低于基线 $ClippyBaseline（可以下调 -ClippyBaseline）" -ForegroundColor Green
    } else {
        Write-Host "[check] clippy 警告 $warnings 条，与基线一致" -ForegroundColor Green
    }
}

# 4) 格式：本仓库从未统一格式化过，这里只报漂移量，供独立批次量化。
if ($Format) {
    Invoke-Step 'cargo fmt --check（只报告，不阻断）' {
        $output = $null
        $exit = 1
        # 同 clippy 段：5.1 下 fmt 写 stderr 会抛 NativeCommandError。
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            $output = @(& cargo fmt --all -- --check 2>&1 | ForEach-Object { $_.ToString() })
            $exit = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previous
        }
        $output | Select-Object -First 40
        if ($exit -eq 0) {
            Write-Host '[check] 格式无漂移' -ForegroundColor Green
        } else {
            Write-Host '[check] 存在格式漂移；不要在本批顺手格式化，先量化再单独提交' -ForegroundColor Yellow
        }
    }
}

Write-Host '[check] 完成' -ForegroundColor Green
