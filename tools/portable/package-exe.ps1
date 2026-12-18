# 注意：本文件必须保存为「UTF-8 带 BOM」。
# Windows PowerShell 5.1 读无 BOM 的文件会按 ANSI(GBK) 解码，中文报错串会被拆成乱码、
# 反手吃掉后面的引号，脚本直接语法错误（"表达式或语句中包含意外的标记"）。
# 同目录上一级的 run.ps1、tools/msix/package.ps1 都是带 BOM 的，保持一致。
<#
.SYNOPSIS
    把 Cabin 打成便携版（免安装目录 + zip）。
.DESCRIPTION
    1. 构建 target/<Configuration> 下的产物（默认 Release）；
    2. 只挑运行时需要的文件（cabin.exe、self-contained 的 Microsoft.*.dll、
       *.pri、语言资源目录、Microsoft.UI.Xaml 资源目录）收进 dist/<名>/；
    3. 压成 dist/<名>.zip，解压即可双击 cabin.exe 运行。

    为什么不是单文件 exe：Cabin 用 Windows App SDK 的 self-contained 部署，
    运行时就是同目录的那批 DLL，exe 里没有嵌入它们（`app/build.rs` 只负责把
    DLL 复制到 target 并嵌入 manifest）。exe 单独拷走必然起不来。
    要「一个文件分发」就用 MSIX（tools/msix/package.ps1）。
.PARAMETER Configuration
    构建配置，Debug / Release，默认 Release。
.PARAMETER Architecture
    目标架构，x64 / arm64，默认 x64（与既有发布产物一致）。
    与宿主架构不一致时会自动加 `--target` 交叉编译。
.PARAMETER SkipBuild
    直接用现有产物打包（调试打包脚本时用）。
.PARAMETER NoZip
    只生成目录，不压 zip。
.EXAMPLE
    ./tools/portable/package-exe.ps1
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [ValidateSet('x64', 'arm64')]
    [string]$Architecture = 'x64',
    [switch]$SkipBuild,
    [switch]$NoZip
)

$ErrorActionPreference = 'Stop'
$root = if ($PSScriptRoot) {
    (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
} else {
    (Get-Location).Path
}
Set-Location $root

# 只有交叉构建才加 `--target`：x64 机器上打默认 x64 包仍落 target/<config>，
# 不改变既有产物路径；ARM64 包落 target/aarch64-pc-windows-msvc/<config>。
$triple = @{ x64 = 'x86_64-pc-windows-msvc'; arm64 = 'aarch64-pc-windows-msvc' }[$Architecture]
$hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
$cross = $Architecture -ne $hostArch
$bin = Join-Path $root "target/$($Configuration.ToLower())"
if ($cross) {
    $bin = Join-Path $root "target/$triple/$($Configuration.ToLower())"
}

if (-not $SkipBuild) {
    # 运行中的实例会锁住 exe / DLL，链接阶段会失败（同 run.ps1、package.ps1）。
    $running = @(Get-Process -Name cabin -ErrorAction SilentlyContinue)
    if ($running.Count -gt 0) {
        Write-Host "[cabin] 结束正在运行的 $($running.Count) 个实例以释放构建产物" -ForegroundColor DarkYellow
        $running | Stop-Process -Force
        $running | Wait-Process -ErrorAction SilentlyContinue
    }

    $cargoArgs = @('build', '-p', 'cabin')
    if ($Configuration -eq 'Release') {
        $cargoArgs += '--release'
    }
    if ($cross) {
        $cargoArgs += @('--target', $triple)
    }
    Write-Host "[cabin] cargo $($cargoArgs -join ' ')" -ForegroundColor Cyan
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "构建失败（cargo exit $LASTEXITCODE）"
    }
}

$exe = Join-Path $bin 'cabin.exe'
if (-not (Test-Path $exe)) {
    throw "找不到 $exe；先构建，或检查 -Configuration"
}

$versionLine = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1
if (-not $versionLine) {
    throw 'Cargo.toml 里找不到 workspace 版本号'
}
$version = $versionLine.Matches[0].Groups[1].Value

$name = "Cabin-$version-win-$Architecture"
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist $name
if (Test-Path $stage) {
    Remove-Item $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage -Force | Out-Null

# 白名单式挑选：target 目录里混着 build / incremental / deps / *.d / *.pdb 等
# 构建中间物，整个目录拷过去会多出几百 MB。列举「不要的」比列举「要的」稳——
# 运行时文件会随 Windows App SDK 版本变化（新增 DLL、新增语言目录），漏拷一个就起不来。
$skipDirs = @('build', 'incremental', 'deps', '.fingerprint', 'examples')
$skipExt = @('.d', '.pdb', '.rlib', '.rmeta', '.exp', '.lib', '.obj', '.ilk')

Get-ChildItem $bin | ForEach-Object {
    if ($_.PSIsContainer) {
        if ($skipDirs -notcontains $_.Name) {
            Copy-Item $_.FullName -Destination $stage -Recurse
        }
    } elseif ($skipExt -notcontains $_.Extension -and -not $_.Name.StartsWith('.cargo-')) {
        Copy-Item $_.FullName -Destination $stage
    }
}

# 解压后双击即可用：附一份最短说明，省得拿到 zip 的人翻仓库。
@"
Cabin $version（$Configuration / win-$Architecture）

双击 cabin.exe 运行。运行时 DLL 必须和 exe 待在同一个目录，
不要只把 cabin.exe 单独拷走（Windows App SDK 是 self-contained 部署）。
"@ | Set-Content -Path (Join-Path $stage 'README.txt') -Encoding UTF8

$size = (Get-ChildItem $stage -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host ("[cabin] 便携目录：{0}（{1:N1} MB）" -f $stage, ($size / 1MB)) -ForegroundColor Green

if (-not $NoZip) {
    $zip = Join-Path $dist "$name.zip"
    if (Test-Path $zip) {
        Remove-Item $zip -Force
    }
    # Compress-Archive 在 5.1 下会按每个文件刷一条进度条，几十 MB 刷出上千行，先关掉进度显示。
    $ProgressPreference = 'SilentlyContinue'
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -CompressionLevel Optimal
    Write-Host ("[cabin] zip：{0}（{1:N1} MB）" -f $zip, ((Get-Item $zip).Length / 1MB)) -ForegroundColor Green
}
