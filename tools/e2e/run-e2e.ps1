# Cabin 真实运行 E2E（当前覆盖剪贴板链路）
#
# 边界说明：
# - 本脚本会启动 GUI、抢前台并截图留证，请由用户手动运行。
# - 功能断言全部落在「文件系统 / 剪贴板数据」上，不做图像识别；
#   截图只在 3 个检查点留证（外部复制后、外部剪切置灰、移动完成后），供人复核。
# - 运行时会抢前台、开关资源管理器窗口，请在没有其它操作时运行。
#
# 用法：
#   powershell -ExecutionPolicy Bypass -File tools\e2e\run-e2e.ps1
#   powershell ... -File tools\e2e\run-e2e.ps1 -SkipBuild
#   powershell ... -File tools\e2e\run-e2e.ps1 -OutRoot target\e2e\manual
#
# 产物：target\e2e\<时间戳>\{e2e-log.txt, cabin-out.log, cabin-err.log, *.png}

param(
    [switch]$SkipBuild,
    [string]$OutRoot = ""
)

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$cabinExe = Join-Path $repo "target\debug\cabin.exe"
$shotProj = Join-Path $repo "tools\shot"
$shotExe = Join-Path $shotProj "target\debug\shot.exe"

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$outDir = if ($OutRoot) { $OutRoot } else { Join-Path $repo "target\e2e\$stamp" }
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$logPath = Join-Path $outDir "e2e-log.txt"

function Log {
    param([string]$Message)
    $line = "[{0}] {1}" -f (Get-Date -Format "HH:mm:ss.fff"), $Message
    Write-Host $line
    Add-Content -Path $logPath -Value $line
}

# ---------------------------------------------------------------- Win32 助手

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class E2EWin
{
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetClassNameW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder sb, int max);
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")]
    public static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")]
    public static extern bool OpenClipboard(IntPtr hWnd);
    [DllImport("user32.dll")]
    public static extern bool CloseClipboard();
    [DllImport("user32.dll")]
    public static extern IntPtr GetClipboardData(uint format);
    [DllImport("user32.dll")]
    public static extern bool IsClipboardFormatAvailable(uint format);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern uint RegisterClipboardFormatW(string name);
    [DllImport("kernel32.dll")]
    public static extern IntPtr GlobalLock(IntPtr hMem);
    [DllImport("kernel32.dll")]
    public static extern bool GlobalUnlock(IntPtr hMem);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public static string ClassOf(IntPtr h)
    {
        var sb = new StringBuilder(256);
        GetClassNameW(h, sb, 256);
        return sb.ToString();
    }

    public static string TitleOf(IntPtr h)
    {
        var sb = new StringBuilder(512);
        GetWindowTextW(h, sb, 512);
        return sb.ToString();
    }

    public static List<IntPtr> TopLevel()
    {
        var list = new List<IntPtr>();
        EnumWindows(delegate (IntPtr h, IntPtr l) {
            if (IsWindowVisible(h)) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public static List<IntPtr> ByClass(string cls)
    {
        var list = new List<IntPtr>();
        foreach (var h in TopLevel())
        {
            if (ClassOf(h) == cls) list.Add(h);
        }
        return list;
    }

    // 按 PID 找主窗口：排除控制台，取面积最大的可见窗口。
    public static IntPtr LargestOfProcess(uint pid, string excludeClass)
    {
        IntPtr best = IntPtr.Zero;
        int bestArea = 0;
        foreach (var h in TopLevel())
        {
            uint p;
            GetWindowThreadProcessId(h, out p);
            if (p != pid) continue;
            if (!string.IsNullOrEmpty(excludeClass) && ClassOf(h) == excludeClass) continue;
            RECT r;
            if (!GetWindowRect(h, out r)) continue;
            int w = r.Right - r.Left;
            int hh = r.Bottom - r.Top;
            if (w < 200 || hh < 150) continue;
            if (w * hh > bestArea) { bestArea = w * hh; best = h; }
        }
        return best;
    }

    public static bool Close(IntPtr h)
    {
        return PostMessageW(h, 0x0010, IntPtr.Zero, IntPtr.Zero);
    }

    public static IntPtr Foreground()
    {
        return GetForegroundWindow();
    }

    // 读「Preferred DropEffect」：DROPEFFECT_MOVE(2) 表示剪贴板处于剪切态。
    public static int DropEffect()
    {
        uint fmt = RegisterClipboardFormatW("Preferred DropEffect");
        if (fmt == 0 || !IsClipboardFormatAvailable(fmt)) return 0;
        if (!OpenClipboard(IntPtr.Zero)) return 0;
        try
        {
            IntPtr h = GetClipboardData(fmt);
            if (h == IntPtr.Zero) return 0;
            IntPtr p = GlobalLock(h);
            if (p == IntPtr.Zero) return 0;
            try { return System.Runtime.InteropServices.Marshal.ReadInt32(p); }
            finally { GlobalUnlock(h); }
        }
        finally { CloseClipboard(); }
    }
}
'@

Add-Type -AssemblyName System.Windows.Forms | Out-Null
Add-Type -AssemblyName UIAutomationClient | Out-Null
Add-Type -AssemblyName UIAutomationTypes | Out-Null

# ---------------------------------------------------------------- 小工具

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw $Message }
}

function Assert-File {
    param([string]$Path, [bool]$Exists = $true)
    $actual = Test-Path -LiteralPath $Path
    Assert-True ($actual -eq $Exists) ("文件断言失败：{0}（期望存在={1}，实际={2}）" -f $Path, $Exists, $actual)
}

function Wait-Until {
    param([scriptblock]$Condition, [int]$TimeoutMs = 8000, [string]$What = "条件")
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 150
    }
    throw ("等待超时：{0}" -f $What)
}

function Get-ClipFiles {
    for ($i = 0; $i -lt 10; $i++) {
        try {
            $list = [System.Windows.Forms.Clipboard]::GetFileDropList()
            return @($list)
        } catch {
            Start-Sleep -Milliseconds 80
        }
    }
    return @()
}

function Get-ClipText {
    for ($i = 0; $i -lt 10; $i++) {
        try {
            return [System.Windows.Forms.Clipboard]::GetText()
        } catch {
            Start-Sleep -Milliseconds 80
        }
    }
    return ""
}

# ---------------------------------------------------------------- 驱动 Cabin / Explorer

function Quote-Arg {
    param([string]$Value)
    if ($Value -match '[\s"]') { return '"' + $Value + '"' }
    return $Value
}

# shot 是独立进程：每次调用给硬超时，窗口消息被卡住时不至于整轮挂死。
function Invoke-Shot {
    param([string[]]$ShotArgs, [int]$TimeoutMs = 20000)
    $line = ($ShotArgs | ForEach-Object { Quote-Arg $_ }) -join ' '
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $shotExe
    $psi.Arguments = $line
    $psi.UseShellExecute = $false
    $proc = [System.Diagnostics.Process]::Start($psi)
    if (-not $proc.WaitForExit($TimeoutMs)) {
        try { $proc.Kill() } catch { }
        throw ("shot 超时 {0}ms：{1}" -f $TimeoutMs, ($ShotArgs -join ' '))
    }
    Assert-True ($proc.ExitCode -eq 0) ("shot 失败（退出码 {0}）：{1}" -f $proc.ExitCode, ($ShotArgs -join ' '))
}

function Send-Key {
    param([IntPtr]$Hwnd, [string]$Keys)
    Invoke-Shot -ShotArgs @("--send", "--hwnd", $Hwnd.ToInt64().ToString(), "--keys", $Keys)
}

function Send-Text {
    param([IntPtr]$Hwnd, [string]$Text)
    Invoke-Shot -ShotArgs @("--send", "--hwnd", $Hwnd.ToInt64().ToString(), "--type", $Text)
}

function Focus-Window {
    param([IntPtr]$Hwnd)
    Invoke-Shot -ShotArgs @("--send", "--hwnd", $Hwnd.ToInt64().ToString(), "--wait", "250")
}

# 启动后焦点可能不在任何元素上，隧道式按键没人接收；先点一下列表区把焦点给窗口。
function Click-Client {
    param([IntPtr]$Hwnd, [int]$X = 640, [int]$Y = 400)
    Invoke-Shot -ShotArgs @("--send", "--hwnd", $Hwnd.ToInt64().ToString(), "--click", ("{0},{1}" -f $X, $Y), "--wait", "200")
}

function Navigate {
    param([IntPtr]$Hwnd, [string]$Path, [string]$Leaf)
    Click-Client $Hwnd
    Send-Key $Hwnd "CTRL+L"
    Start-Sleep -Milliseconds 550
    # 地址栏进入编辑态时只回填当前路径、不选中：不先全选，键入会插在光标处拼成坏路径。
    Send-Key $Hwnd "CTRL+A"
    Start-Sleep -Milliseconds 200
    Send-Text $Hwnd $Path
    Start-Sleep -Milliseconds 300
    Send-Key $Hwnd "ENTER"
    Wait-Until { [E2EWin]::TitleOf($Hwnd) -like "*$Leaf*" } 10000 ("导航到 {0}（当前标题「{1}」）" -f $Path, [E2EWin]::TitleOf($Hwnd))
    Start-Sleep -Milliseconds 600
}

function Open-ExplorerAt {
    param([string]$Path, [string]$Leaf)
    $before = @{}
    foreach ($h in [E2EWin]::ByClass("CabinetWClass")) { $before[$h] = $true }
    Start-Process -FilePath "explorer.exe" -ArgumentList ("/n,`"{0}`"" -f $Path) | Out-Null
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 12000) {
        foreach ($h in [E2EWin]::ByClass("CabinetWClass")) {
            if (-not $before.ContainsKey($h)) {
                if ([E2EWin]::TitleOf($h) -like "*$Leaf*") {
                    Start-Sleep -Milliseconds 600
                    return $h
                }
            }
        }
        Start-Sleep -Milliseconds 200
    }
    throw ("打不开资源管理器：{0}" -f $Path)
}

function Save-Shot {
    param([IntPtr]$Hwnd, [string]$Name)
    $path = Join-Path $outDir ($Name + ".png")
    Invoke-Shot -ShotArgs @("--grab-hwnd", $Hwnd.ToInt64().ToString(), "--out", $path)
    Log ("截图 {0}" -f $path)
}

# 「粘贴」按钮的启用态：这正是「外部复制后粘贴立即可用」的可断言版本。
function Test-PasteEnabled {
    param([IntPtr]$Hwnd)
    try {
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($Hwnd)
        $cond = New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement]::NameProperty, "粘贴")
        $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
        if ($null -eq $el) { return $false }
        return [bool]$el.Current.IsEnabled
    } catch {
        return $false
    }
}

# ---------------------------------------------------------------- 准备

if (-not $SkipBuild) {
    Log "构建 shot"
    Push-Location $repo
    try {
        & cargo build --manifest-path (Join-Path $shotProj "Cargo.toml")
        Assert-True ($LASTEXITCODE -eq 0) "shot 构建失败"
        Log "构建 cabin"
        & cargo build -p cabin
        Assert-True ($LASTEXITCODE -eq 0) "cabin 构建失败"
    } finally {
        Pop-Location
    }
}

Assert-True (Test-Path -LiteralPath $cabinExe) ("找不到 {0}，先构建" -f $cabinExe)
Assert-True (Test-Path -LiteralPath $shotExe) ("找不到 {0}，先构建" -f $shotExe)

$root = Join-Path $env:TEMP ("cabin-e2e-" + $stamp)
$cabin = $null
$explorers = New-Object System.Collections.ArrayList

try {
    # 两套独立的源 / 目标目录：外部复制、外部剪切各用一套，避免互相污染。
    foreach ($d in @("A\srcA", "A\dstA", "B\srcB", "B\dstB", "C\dstC")) {
        New-Item -ItemType Directory -Force -Path (Join-Path $root $d) | Out-Null
    }
    Set-Content -LiteralPath (Join-Path $root "A\srcA\a.txt") -Value "alpha" -NoNewline
    Set-Content -LiteralPath (Join-Path $root "A\srcA\b.txt") -Value "beta" -NoNewline
    Set-Content -LiteralPath (Join-Path $root "B\srcB\a.txt") -Value "alpha" -NoNewline
    Set-Content -LiteralPath (Join-Path $root "B\srcB\b.txt") -Value "beta" -NoNewline

    Log ("准备目录 {0}" -f $root)
    $cabin = Start-Process -FilePath $cabinExe -WorkingDirectory $repo -PassThru `
        -RedirectStandardOutput (Join-Path $outDir "cabin-out.log") `
        -RedirectStandardError (Join-Path $outDir "cabin-err.log")

    $cabinHwnd = [IntPtr]::Zero
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt 30000) {
        if ($cabin.HasExited) {
            throw ("cabin 提前退出（退出码 {0}），看 {1}" -f $cabin.ExitCode, (Join-Path $outDir "cabin-err.log"))
        }
        $cabinHwnd = [E2EWin]::LargestOfProcess([uint32]$cabin.Id, "ConsoleWindowClass")
        if ($cabinHwnd -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 250
    }
    Assert-True ($cabinHwnd -ne [IntPtr]::Zero) "等不到 Cabin 主窗口"
    Log ("Cabin 主窗口 hwnd={0}" -f $cabinHwnd.ToInt64())
    Start-Sleep -Milliseconds 1200

    # ------------------------------------------------------------ T1 外部复制 → 粘贴（复制语义）
    Log "T1 资源管理器复制 → Cabin 粘贴"
    $dstA = Join-Path $root "A\dstA"
    Navigate $cabinHwnd $dstA "dstA"

    $exp = Open-ExplorerAt (Join-Path $root "A\srcA") "srcA"
    [void]$explorers.Add($exp)
    Send-Key $exp "CTRL+A"
    Start-Sleep -Milliseconds 500
    Send-Key $exp "CTRL+C"
    Start-Sleep -Milliseconds 700
    [E2EWin]::Close($exp) | Out-Null
    Start-Sleep -Milliseconds 400

    Wait-Until { (Get-ClipFiles).Count -eq 2 } 6000 "剪贴板里出现 2 个文件"
    Focus-Window $cabinHwnd
    Wait-Until { Test-PasteEnabled $cabinHwnd } 8000 "外部复制后「粘贴」按钮应立即启用"
    Save-Shot $cabinHwnd "01-after-external-copy"

    Send-Key $cabinHwnd "CTRL+V"
    Wait-Until { (Test-Path -LiteralPath (Join-Path $dstA "a.txt")) -and (Test-Path -LiteralPath (Join-Path $dstA "b.txt")) } 15000 "粘贴后目标目录出现两个文件"
    Assert-True ((Get-Content -LiteralPath (Join-Path $dstA "a.txt") -Raw) -eq "alpha") "粘贴后的 a.txt 内容不符"
    $left = (Get-ClipFiles).Count
    Assert-True ($left -eq 2) ("复制粘贴后剪贴板不应清空（实际 {0} 个文件）" -f $left)
    Log "T1 通过"

    # ------------------------------------------------------------ T2 外部剪切 → 置灰 → 粘贴移动
    Log "T2 资源管理器剪切 → Cabin 粘贴移动"
    $srcB = Join-Path $root "B\srcB"
    $dstB = Join-Path $root "B\dstB"
    Navigate $cabinHwnd $srcB "srcB"

    $exp2 = Open-ExplorerAt $srcB "srcB"
    [void]$explorers.Add($exp2)
    Send-Key $exp2 "CTRL+A"
    Start-Sleep -Milliseconds 500
    Send-Key $exp2 "CTRL+X"
    Start-Sleep -Milliseconds 700
    [E2EWin]::Close($exp2) | Out-Null
    Start-Sleep -Milliseconds 500

    Wait-Until { (Get-ClipFiles).Count -eq 2 } 6000 "剪切后剪贴板里有 2 个文件"
    Focus-Window $cabinHwnd
    Wait-Until { Test-PasteEnabled $cabinHwnd } 8000 "外部剪切后「粘贴」按钮应立即启用"
    Start-Sleep -Milliseconds 800
    Save-Shot $cabinHwnd "02-external-cut-gray"

    Navigate $cabinHwnd $dstB "dstB"
    Send-Key $cabinHwnd "CTRL+V"
    Wait-Until { (Test-Path -LiteralPath (Join-Path $dstB "a.txt")) -and (Test-Path -LiteralPath (Join-Path $dstB "b.txt")) } 15000 "剪切粘贴后目标目录出现两个文件"
    Assert-File (Join-Path $srcB "a.txt") $false
    Assert-File (Join-Path $srcB "b.txt") $false
    Wait-Until { (Get-ClipFiles).Count -eq 0 } 6000 "剪切粘贴后剪贴板应被清空"
    Save-Shot $cabinHwnd "03-after-cut-paste"
    Log "T2 通过"

    # ------------------------------------------------------------ T3 Cabin 内剪切 + 复制路径
    Log "T3 Cabin 内剪切 / 复制路径"
    $dstC = Join-Path $root "C\dstC"
    Navigate $cabinHwnd $dstA "dstA"
    Send-Key $cabinHwnd "CTRL+A"
    Start-Sleep -Milliseconds 300
    Send-Key $cabinHwnd "CTRL+SHIFT+C"
    Start-Sleep -Milliseconds 900

    $text = Get-ClipText
    $expected = ('"{0}"' -f (Join-Path $dstA "a.txt")) + "`r`n" + ('"{0}"' -f (Join-Path $dstA "b.txt"))
    Assert-True ($text -eq $expected) ("复制路径文本不符：期望 <{0}> 实际 <{1}>" -f $expected, $text)

    Send-Key $cabinHwnd "CTRL+X"
    Start-Sleep -Milliseconds 600
    Wait-Until { (Get-ClipFiles).Count -eq 2 } 6000 "Cabin 剪切后剪贴板里有 2 个文件"

    Navigate $cabinHwnd $dstC "dstC"
    Send-Key $cabinHwnd "CTRL+V"
    Wait-Until { (Test-Path -LiteralPath (Join-Path $dstC "a.txt")) -and (Test-Path -LiteralPath (Join-Path $dstC "b.txt")) } 15000 "Cabin 内剪切粘贴后目标目录出现两个文件"
    Assert-File (Join-Path $dstA "a.txt") $false
    Wait-Until { (Get-ClipFiles).Count -eq 0 } 6000 "Cabin 内剪切粘贴后剪贴板应被清空"
    Log "T3 通过"

    Log "全部通过"
} catch {
    Log ("失败：{0}" -f $_.Exception.Message)
    if ($_.ScriptStackTrace) { Add-Content -Path $logPath -Value $_.ScriptStackTrace }
    exit 1
} finally {
    foreach ($h in $explorers) {
        try { [E2EWin]::Close($h) | Out-Null } catch { }
    }
    if ($cabin -and -not $cabin.HasExited) {
        try { Stop-Process -Id $cabin.Id -Force } catch { }
    }
    if (Test-Path -LiteralPath $root) {
        Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
    }
    Log ("产物目录：{0}" -f $outDir)
}
