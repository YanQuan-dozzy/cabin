<#
.SYNOPSIS
    把 Cabin 打包成 MSIX。
.DESCRIPTION
    1. 构建 target/<Configuration> 下的产物（默认 Release）；
    2. 把 exe、self-contained 运行时 DLL 和图标资产收进暂存目录；
    3. 用 Windows SDK 的 makeappx.exe 生成 .msix；
    4. 可选 -Sign：没有证书时用 New-SelfSignedCertificate 生成一张开发证书（CN=Cabin）并签名。

    打包不需要管理员权限；安装才需要（证书要进「受信任人」，或用开发者模式做松散注册）。
.PARAMETER Configuration
    构建配置，Debug / Release，默认 Release。
.PARAMETER Architecture
    目标架构，x64 / arm64，默认 x64。清单的 ProcessorArchitecture 与产物文件名都跟着它走；
    与宿主架构不一致时会自动加 `--target` 交叉编译。
.PARAMETER SkipBuild
    直接用现有产物打包（调试打包脚本时用，省一次构建）。
.PARAMETER Sign
    生成 / 复用开发证书并签名。
.PARAMETER CertPath
    已有 .pfx 的路径；不传则使用 / 生成开发证书。
.PARAMETER CertPassword
    .pfx 密码，开发证书默认 cabin。
.EXAMPLE
    ./tools/msix/package.ps1
.EXAMPLE
    ./tools/msix/package.ps1 -Sign
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [ValidateSet('x64', 'arm64')]
    [string]$Architecture = 'x64',
    [switch]$SkipBuild,
    [switch]$Sign,
    [string]$CertPath,
    [string]$CertPassword = 'cabin'
)

$ErrorActionPreference = 'Stop'
$root = if ($PSScriptRoot) {
    (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
} else {
    (Get-Location).Path
}
Set-Location $root

# 同 package-exe.ps1：只有交叉构建才加 `--target`，默认 x64 构建仍走 target/<config>。
$triple = @{ x64 = 'x86_64-pc-windows-msvc'; arm64 = 'aarch64-pc-windows-msvc' }[$Architecture]
$hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
$cross = $Architecture -ne $hostArch
$bin = Join-Path $root "target/$($Configuration.ToLower())"
if ($cross) {
    $bin = Join-Path $root "target/$triple/$($Configuration.ToLower())"
}

# 只在真构建时结束运行中的实例：DLL / exe 被占用会让链接失败（同 run.ps1）。
if (-not $SkipBuild) {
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

# 找不到图标资产时补生成一次（生成脚本同时负责 cabin.ico）。
$assets = Join-Path $root 'packaging/Assets'
if (-not (Test-Path (Join-Path $assets 'Square150x150Logo.png'))) {
    Write-Host "[cabin] 图标资产缺失，先运行 make-icon.ps1" -ForegroundColor DarkYellow
    & (Join-Path $PSScriptRoot 'make-icon.ps1')
}

# 版本号取 workspace：MSIX 要求四段，Cargo 是三段。
$versionLine = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1
if (-not $versionLine) {
    throw 'Cargo.toml 里找不到 workspace 版本号'
}
$version = $versionLine.Matches[0].Groups[1].Value
$packageVersion = "$version.0"

$outDir = Join-Path $root 'target/msix'
$stage = Join-Path $outDir 'Cabin'
if (Test-Path $stage) {
    Remove-Item $stage -Recurse -Force
}
New-Item -ItemType Directory -Path $stage -Force | Out-Null

# 只收运行时需要的东西：exe、同一目录下的 DLL、可选的资源包。
# 不整目录拷贝是为了避开 .deps / incremental / *.pdb 这些构建中间物。
Copy-Item $exe $stage
Get-ChildItem $bin -Filter '*.dll' -File | Copy-Item -Destination $stage
Get-ChildItem $bin -Filter '*.pri' -File -ErrorAction SilentlyContinue | Copy-Item -Destination $stage

# 清单版本与架构替换。用无 BOM 的 UTF-8 写，makeappx 对 BOM 的容忍度不稳定。
$manifest = Get-Content (Join-Path $root 'packaging/AppxManifest.xml') -Raw -Encoding UTF8
$manifest = $manifest.Replace('__VERSION__', $packageVersion).Replace('__ARCH__', $Architecture)
$manifestPath = Join-Path $stage 'AppxManifest.xml'
[IO.File]::WriteAllText($manifestPath, $manifest, (New-Object System.Text.UTF8Encoding($false)))

Copy-Item $assets (Join-Path $stage 'Assets') -Recurse

$makeappx = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe' -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $makeappx) {
    throw '找不到 makeappx.exe，请安装 Windows SDK（含「MSIX 打包工具」）'
}

$msix = Join-Path $outDir ("Cabin-{0}-{1}.msix" -f $version, $Architecture)
Write-Host "[cabin] makeappx pack -> $msix" -ForegroundColor Cyan
& $makeappx.FullName pack /o /d $stage /p $msix
if ($LASTEXITCODE -ne 0) {
    throw "makeappx 失败（exit $LASTEXITCODE）"
}

if ($Sign) {
    $signtool = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe' -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $signtool) {
        throw '找不到 signtool.exe，请安装 Windows SDK'
    }

    if (-not $CertPath) {
        $cert = Get-ChildItem Cert:\CurrentUser\My |
            Where-Object { $_.Subject -eq 'CN=Cabin' -and $_.HasPrivateKey } |
            Select-Object -First 1
        if (-not $cert) {
            Write-Host "[cabin] 生成开发证书 CN=Cabin（只用于本机测试）" -ForegroundColor DarkYellow
            $cert = New-SelfSignedCertificate `
                -Type Custom `
                -Subject 'CN=Cabin' `
                -KeyUsage DigitalSignature `
                -KeyExportPolicy Exportable `
                -FriendlyName 'Cabin MSIX dev' `
                -CertStoreLocation 'Cert:\CurrentUser\My' `
                -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3') `
                -NotAfter (Get-Date).AddYears(5)
        }
        $CertPath = Join-Path $outDir 'cabin-dev.pfx'
        $secure = ConvertTo-SecureString -String $CertPassword -Force -AsPlainText
        Export-PfxCertificate -Cert $cert -FilePath $CertPath -Password $secure | Out-Null
        Export-Certificate -Cert $cert -FilePath (Join-Path $outDir 'cabin-dev.cer') | Out-Null
    }

    Write-Host "[cabin] signtool sign -> $msix" -ForegroundColor Cyan
    & $signtool.FullName sign /fd SHA256 /f $CertPath /p $CertPassword $msix
    if ($LASTEXITCODE -ne 0) {
        throw "signtool 失败（exit $LASTEXITCODE）"
    }
}

Write-Host ''
Write-Host "[cabin] 打包完成：$msix" -ForegroundColor Green
Write-Host "[cabin] 暂存目录：$stage" -ForegroundColor Green
Write-Host ''
Write-Host '安装方式（二选一）：' -ForegroundColor Cyan
Write-Host "  开发调试（需要「开发者模式」，免签名，目录不能删）："
Write-Host "    Add-AppxPackage -Register `"$manifestPath`""
Write-Host "  正式安装（需要先信任证书，管理员 PowerShell）："
Write-Host "    Import-Certificate -FilePath `"$outDir\cabin-dev.cer`" -CertStoreLocation Cert:\LocalMachine\TrustedPeople"
Write-Host "    Add-AppxPackage -Path `"$msix`""
