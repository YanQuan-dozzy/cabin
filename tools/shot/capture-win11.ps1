<#
.SYNOPSIS
    在 Win11 设备上采集原生资源管理器参考图（客户区 + 整窗 + 弹出菜单）。

.DESCRIPTION
    用 UI Automation 定位资源管理器的标签、命令栏与文件行，用 PrintWindow /
    BitBlt 抓图。和 tools/shot 的区别：这里不依赖像素坐标，缩放不是 100% 也能对准
    控件，适合本机 125% 的场景。

    输出：
      <OutDir>/<ID>-<slug>-client.png   客户区，尺寸 = 1280x800 DIP * 当前缩放
      <OutDir>/<ID>-<slug>-full.png     整窗
      <OutDir>/<ID>-<slug>-popup.png    弹出菜单（仅菜单类场景）
      <OutDir>/meta.json                每张图的截图条件与 UIA 校验结果

.EXAMPLE
    ./tools/shot/capture-win11.ps1

.EXAMPLE
    ./tools/shot/capture-win11.ps1 -Only A05,E05,F02 -OutDir target/shots/local-win11
#>
[CmdletBinding()]
param(
    [string]$OutDir = 'target/shots',
    [string]$Fixture = 'fixtures/FT-Fixture',
    [string]$Only = '',
    [string]$Client = '1280x800',
    [switch]$KeepOpen
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

Add-Type -ReferencedAssemblies 'System.Drawing.dll' -TypeDefinition @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class CabinCapture
{
    public delegate bool EnumProc(IntPtr h, IntPtr l);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int left, top, right, bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int x, y; }

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }

    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT { public uint type; public uint pad; public KEYBDINPUT ki; [MarshalAs(UnmanagedType.ByValArray, SizeConst = 8)] public byte[] tail; }

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr p, EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr extra);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint map);
    [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] inputs, int cb);
    [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr h);
    [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr h, IntPtr dc);
    [DllImport("gdi32.dll")] public static extern bool BitBlt(IntPtr dst, int x, int y, int cx, int cy, IntPtr src, int sx, int sy, uint rop);

    public static string ClassOf(IntPtr h) { var b = new StringBuilder(256); GetClassName(h, b, 256); return b.ToString(); }
    public static string TitleOf(IntPtr h) { var b = new StringBuilder(512); GetWindowText(h, b, 512); return b.ToString(); }

    public static List<IntPtr> CabinetWindows()
    {
        var list = new List<IntPtr>();
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            if (IsWindowVisible(h) && ClassOf(h) == "CabinetWClass") list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public static List<IntPtr> VisibleTopWindows()
    {
        var list = new List<IntPtr>();
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            if (IsWindowVisible(h)) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public static uint PidOf(IntPtr h)
    {
        uint pid;
        GetWindowThreadProcessId(h, out pid);
        return pid;
    }

    public static List<IntPtr> ChildrenOfClass(IntPtr parent, string cls)
    {
        var list = new List<IntPtr>();
        EnumChildWindows(parent, delegate(IntPtr h, IntPtr l) {
            if (ClassOf(h) == cls) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public static bool ForceForeground(IntPtr h)
    {
        ShowWindow(h, 9);
        if (GetForegroundWindow() == h) return true;
        keybd_event(0x12, 0, 0, IntPtr.Zero);
        keybd_event(0x12, 0, 2, IntPtr.Zero);
        System.Threading.Thread.Sleep(90);
        SetForegroundWindow(h);
        System.Threading.Thread.Sleep(350);
        if (GetForegroundWindow() == h) return true;
        SetWindowPos(h, (IntPtr)(-1), 0, 0, 0, 0, 3);
        SetWindowPos(h, (IntPtr)(-2), 0, 0, 0, 0, 3);
        System.Threading.Thread.Sleep(300);
        return GetForegroundWindow() == h;
    }

    public static void SizeClient(IntPtr h, int dipW, int dipH)
    {
        uint dpi = GetDpiForWindow(h);
        double s = dpi / 96.0;
        RECT wr; GetWindowRect(h, out wr);
        RECT cr; GetClientRect(h, out cr);
        int dw = (wr.right - wr.left) - (cr.right - cr.left);
        int dh = (wr.bottom - wr.top) - (cr.bottom - cr.top);
        SetWindowPos(h, IntPtr.Zero, 0, 0,
            (int)Math.Round(dipW * s) + dw,
            (int)Math.Round(dipH * s) + dh,
            0x0004 | 0x0010);
    }

    public static void Combo(int[] keys)
    {
        for (int i = 0; i < keys.Length; i++)
        {
            keybd_event((byte)keys[i], (byte)MapVirtualKey((uint)keys[i], 0), 0, IntPtr.Zero);
            System.Threading.Thread.Sleep(50);
        }
        for (int i = keys.Length - 1; i >= 0; i--)
        {
            keybd_event((byte)keys[i], (byte)MapVirtualKey((uint)keys[i], 0), 2, IntPtr.Zero);
            System.Threading.Thread.Sleep(50);
        }
    }

    public static void Text(string s)
    {
        var seq = new List<INPUT>();
        foreach (char ch in s)
        {
            INPUT down = new INPUT();
            down.type = 1;
            down.pad = 0;
            down.tail = new byte[8];
            down.ki.wVk = 0;
            down.ki.wScan = ch;
            down.ki.dwFlags = 4;
            down.ki.dwExtraInfo = IntPtr.Zero;
            INPUT up = down;
            up.ki.dwFlags = 4 | 2;
            seq.Add(down);
            seq.Add(up);
        }
        SendInput((uint)seq.Count, seq.ToArray(), Marshal.SizeOf(typeof(INPUT)));
        System.Threading.Thread.Sleep(180);
    }

    /// <summary>PrintWindow(PW_RENDERFULLCONTENT)，不受遮挡影响。</summary>
    public static Bitmap Print(IntPtr h)
    {
        RECT r; GetWindowRect(h, out r);
        int w = r.right - r.left, hh = r.bottom - r.top;
        if (w <= 0 || hh <= 0) return null;
        var bmp = new Bitmap(w, hh, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            IntPtr dc = g.GetHdc();
            PrintWindow(h, dc, 2);
            g.ReleaseHdc(dc);
        }
        return bmp;
    }

    static double Brightness(Bitmap b)
    {
        if (b == null) return 0;
        long sum = 0; int n = 0;
        int sx = Math.Max(1, b.Width / 24), sy = Math.Max(1, b.Height / 24);
        for (int y = 0; y < b.Height; y += sy)
        {
            for (int x = 0; x < b.Width; x += sx)
            {
                Color c = b.GetPixel(x, y);
                sum += (c.R + c.G + c.B) / 3;
                n++;
            }
        }
        return n == 0 ? 0 : (double)sum / n;
    }

    /// <summary>
    /// 经典菜单（#32768）对 PrintWindow 的支持不稳定：依次尝试几种抓法，
    /// 取亮度最高的一张，全黑就返回 null，避免把黑块贴进整窗图。
    /// </summary>
    public static Bitmap PrintSmart(IntPtr h)
    {
        Bitmap best = Print(h);
        double score = Brightness(best);
        if (score > 8) return best;

        RECT r; GetWindowRect(h, out r);
        int w = r.right - r.left, hh = r.bottom - r.top;
        if (w <= 0 || hh <= 0) return null;

        foreach (uint flag in new uint[] { 0, 1 })
        {
            var bmp = new Bitmap(w, hh, PixelFormat.Format32bppArgb);
            using (var g = Graphics.FromImage(bmp))
            {
                IntPtr dc = g.GetHdc();
                PrintWindow(h, dc, flag);
                g.ReleaseHdc(dc);
            }
            double s = Brightness(bmp);
            if (s > score) { if (best != null) best.Dispose(); best = bmp; score = s; }
            else bmp.Dispose();
            if (score > 8) return best;
        }

        // 菜单自己的 DC 有时还能读到内容。
        using (var bmp = new Bitmap(w, hh, PixelFormat.Format32bppArgb))
        {
            using (var g = Graphics.FromImage(bmp))
            {
                IntPtr dst = g.GetHdc();
                IntPtr src = GetDC(h);
                BitBlt(dst, 0, 0, w, hh, src, 0, 0, 0x00CC0020);
                ReleaseDC(h, src);
                g.ReleaseHdc(dst);
            }
            double s = Brightness(bmp);
            if (s > score) { if (best != null) best.Dispose(); best = (Bitmap)bmp.Clone(); score = s; }
        }
        if (score <= 8) { if (best != null) best.Dispose(); return null; }
        return best;
    }

    /// <summary>屏幕抓取指定矩形，抓弹出的菜单时用。</summary>
    public static Bitmap Grab(int x, int y, int w, int h)
    {
        if (w <= 0 || h <= 0) return null;
        var bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            IntPtr dst = g.GetHdc();
            IntPtr src = GetDC(IntPtr.Zero);
            BitBlt(dst, 0, 0, w, h, src, x, y, 0x00CC0020);
            ReleaseDC(IntPtr.Zero, src);
            g.ReleaseHdc(dst);
        }
        return bmp;
    }

    public static RECT WindowRect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r; }
    public static RECT ClientRect(IntPtr h) { RECT r; GetClientRect(h, out r); return r; }
    public static POINT ClientOrigin(IntPtr h) { POINT p = new POINT(); ClientToScreen(h, ref p); return p; }
}
'@

function Write-Log([string]$Text) { Write-Host "[capture] $Text" }

# ---------------------------------------------------------------- UIA 基础

function Get-CabinetList { return [CabinCapture]::CabinetWindows() }

function Find-NewCabinet($Before) {
    $deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $deadline) {
        foreach ($h in Get-CabinetList) {
            if (-not $Before.Contains($h)) { return $h }
        }
        Start-Sleep -Milliseconds 120
    }
    return [IntPtr]::Zero
}

function Get-BridgeElements([IntPtr]$Hwnd) {
    $result = New-Object System.Collections.ArrayList
    foreach ($bridge in [CabinCapture]::ChildrenOfClass($Hwnd, 'Microsoft.UI.Content.DesktopChildSiteBridge')) {
        $el = [System.Windows.Automation.AutomationElement]::FromHandle($bridge)
        $all = $el.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
        foreach ($e in $all) { [void]$result.Add($e) }
    }
    return ,$result
}

function Get-ShellElement([IntPtr]$Hwnd) {
    $views = [CabinCapture]::ChildrenOfClass($Hwnd, 'SHELLDLL_DefView')
    if ($views.Count -eq 0) { return $null }
    return [System.Windows.Automation.AutomationElement]::FromHandle($views[0])
}

function Get-ShellElements([IntPtr]$Hwnd) {
    $shell = Get-ShellElement $Hwnd
    if ($null -eq $shell) { return @() }
    return $shell.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
}

function Find-ElementByName($Elements, [string]$Name) {
    foreach ($e in $Elements) { if ($e.Current.Name -eq $Name) { return $e } }
    return $null
}

function Find-ElementByAutomationId($Elements, [string]$Id) {
    foreach ($e in $Elements) { if ($e.Current.AutomationId -eq $Id) { return $e } }
    return $null
}

function Find-ListItem($ShellElements, [string]$Name) {
    foreach ($e in $ShellElements) {
        $c = $e.Current
        if ($c.ControlType.ProgrammaticName -eq 'ControlType.ListItem' -and $c.Name -eq $Name) { return $e }
    }
    return $null
}

function Get-FirstListItem($ShellElements) {
    foreach ($e in $ShellElements) {
        if ($e.Current.ControlType.ProgrammaticName -eq 'ControlType.ListItem') { return $e }
    }
    return $null
}

function Get-StatusText([IntPtr]$Hwnd) {
    $texts = New-Object System.Collections.ArrayList
    foreach ($child in [CabinCapture]::ChildrenOfClass($Hwnd, 'DUIViewWndClassName')) {
        $el = [System.Windows.Automation.AutomationElement]::FromHandle($child)
        $all = $el.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
        foreach ($e in $all) {
            $c = $e.Current
            if ($c.AutomationId -eq 'PropertyValue' -and $c.ControlType.ProgrammaticName -eq 'ControlType.Text') {
                [void]$texts.Add($c.Name)
            }
        }
        if ($texts.Count -gt 0) { break }
    }
    return ($texts -join ' | ')
}

function Get-TabCount([IntPtr]$Hwnd) {
    $n = 0
    foreach ($e in (Get-BridgeElements $Hwnd)) {
        if ($e.Current.ControlType.ProgrammaticName -eq 'ControlType.TabItem') { $n++ }
    }
    return $n
}

function Get-CutEnabled([IntPtr]$Hwnd) {
    foreach ($e in (Get-BridgeElements $Hwnd)) {
        $c = $e.Current
        if ($c.ControlType.ProgrammaticName -eq 'ControlType.Button' -and $c.Name -match '^剪切') { return $c.IsEnabled }
    }
    return $false
}

function Get-ViewRadios([IntPtr]$Hwnd) {
    $seen = @{}
    $result = New-Object System.Collections.ArrayList
    foreach ($cls in @('DUIViewWndClassName', 'SHELLDLL_DefView')) {
        foreach ($child in [CabinCapture]::ChildrenOfClass($Hwnd, $cls)) {
            $el = [System.Windows.Automation.AutomationElement]::FromHandle($child)
            $all = $el.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
            foreach ($e in $all) {
                $c = $e.Current
                if ($c.ControlType.ProgrammaticName -eq 'ControlType.RadioButton' -and -not $seen.ContainsKey($c.Name)) {
                    $seen[$c.Name] = $true
                    [void]$result.Add($e)
                }
            }
        }
    }
    return ,$result
}

function Get-ViewEvidence([IntPtr]$Hwnd) {
    $first = Get-FirstListItem (Get-ShellElements $Hwnd)
    $w = 0; $h = 0
    if ($null -ne $first) {
        $r = $first.Current.BoundingRectangle
        $w = [int]$r.Width; $h = [int]$r.Height
    }
    $mode = ''
    $radios = @()
    foreach ($e in (Get-ViewRadios $Hwnd)) {
        $c = $e.Current
        $sel = ''
        try {
            $sel = $e.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected
            if ($sel) { $mode = $c.Name }
        } catch { $sel = 'n/a' }
        $radios += ("{0}={1}" -f $c.Name, $sel)
    }
    return [pscustomobject]@{ firstItem = @($w, $h); mode = $mode; radios = ($radios -join '; ') }
}

function Get-ActiveTab([IntPtr]$Hwnd) {
    foreach ($e in (Get-BridgeElements $Hwnd)) {
        $c = $e.Current
        if ($c.ControlType.ProgrammaticName -eq 'ControlType.TabItem') {
            try {
                if ($e.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Current.IsSelected) { return $c.Name }
            } catch { }
        }
    }
    return ''
}

function Select-FirstTab([IntPtr]$Hwnd) {
    foreach ($e in (Get-BridgeElements $Hwnd)) {
        if ($e.Current.ControlType.ProgrammaticName -eq 'ControlType.TabItem') {
            try {
                $e.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
                $e.SetFocus()
                Start-Sleep -Milliseconds 600
                return $true
            } catch { }
        }
    }
    return $false
}

function Reset-Tabs([IntPtr]$Hwnd) {
    $guard = 0
    while ((Get-TabCount $Hwnd) -gt 1 -and $guard -lt 8) {
        [CabinCapture]::Combo(@(0x11, 0x57))   # Ctrl+W
        Start-Sleep -Milliseconds 700
        $guard++
    }
}

# ---------------------------------------------------------------- 动作

function Invoke-Element($Element) {
    $patterns = $Element.GetSupportedPatterns()
    foreach ($p in $patterns) {
        if ($p.ProgrammaticName -eq 'InvokePatternIdentifiers.Pattern') {
            $Element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            return $true
        }
    }
    foreach ($p in $patterns) {
        if ($p.ProgrammaticName -eq 'SelectionItemPatternIdentifiers.Pattern') {
            $Element.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
            return $true
        }
    }
    return $false
}

function Open-CommandMenu([IntPtr]$Hwnd, [string]$ButtonName) {
    $elements = Get-BridgeElements $Hwnd
    $button = Find-ElementByName $elements $ButtonName
    if ($null -eq $button) { throw "找不到命令栏按钮「$ButtonName」" }
    if (-not (Invoke-Element $button)) { throw "按钮「$ButtonName」不支持 Invoke" }
    Start-Sleep -Milliseconds 750
}

function Select-Item([IntPtr]$Hwnd, [string]$Name) {
    $item = Find-ListItem (Get-ShellElements $Hwnd) $Name
    if ($null -eq $item) { throw "找不到文件项「$Name」" }
    $pattern = $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $pattern.Select()
    $item.SetFocus()
    Start-Sleep -Milliseconds 350
    if (-not $pattern.Current.IsSelected) {
        # 选中态偶尔被地址栏或重试抢走，用空格再点一次（空格只选不开）。
        [CabinCapture]::Combo(@(0x20))
        Start-Sleep -Milliseconds 350
    }
    return $item
}

function Select-AllItems([IntPtr]$Hwnd) {
    [CabinCapture]::Combo(@(0x11, 0x41))
    Start-Sleep -Milliseconds 500
}

function Deselect-All([IntPtr]$Hwnd) {
    $item = Get-FirstListItem (Get-ShellElements $Hwnd)
    if ($null -ne $item) { $item.SetFocus() }
    [CabinCapture]::Combo(@(0x1B))
    [CabinCapture]::Combo(@(0x74))   # F5：重新加载，顺带清掉选区
    Start-Sleep -Milliseconds 700
}

function Set-View([IntPtr]$Hwnd, [string]$View) {
    $item = Get-FirstListItem (Get-ShellElements $Hwnd)
    if ($null -ne $item) {
        $item.SetFocus()
        Start-Sleep -Milliseconds 200
    } else {
        $shell = Get-ShellElement $Hwnd
        if ($null -ne $shell) { $shell.SetFocus(); Start-Sleep -Milliseconds 200 }
    }

    # 状态栏右下角只有「详细信息 / 大图标」两个单选，优先用它：比菜单键盘导航确定。
    $radioName = ''
    if ($View -eq 'details') { $radioName = '详细信息' }
    if ($View -eq 'large') { $radioName = '大图标' }
    if ($radioName) {
        foreach ($e in (Get-ViewRadios $Hwnd)) {
            $c = $e.Current
            if ($c.Name -eq $radioName) {
                if (Invoke-Element $e) { Start-Sleep -Milliseconds 900; return }
            }
        }
    }

    $key = switch ($View) {
        'details' { 0x36 }
        'large' { 0x32 }
        'medium' { 0x33 }
        'list' { 0x35 }
        default { 0 }
    }
    if ($key -ne 0) {
        [CabinCapture]::Combo(@(0x11, 0x10, $key))
        Start-Sleep -Milliseconds 900
    }
}

function Get-WindowTitle([IntPtr]$Hwnd) { return [CabinCapture]::TitleOf($Hwnd) }

function Focus-AddressBar([IntPtr]$Hwnd) {
    $addr = $null
    for ($i = 0; $i -lt 8; $i++) {
        [CabinCapture]::Combo(@(0x11, 0x4C))
        Start-Sleep -Milliseconds 280
        $addr = Find-ElementByName (Get-BridgeElements $Hwnd) '地址栏'
        if ($null -ne $addr) {
            $focused = $false
            try { $focused = $addr.Current.HasKeyboardFocus } catch { }
            if ($focused) { return $addr }
        }
        Start-Sleep -Milliseconds 220
    }
    return $addr
}

function Navigate-To([IntPtr]$Hwnd, [string]$Path) {
    $expect = Split-Path $Path -Leaf
    if ($Path -like 'shell:*') { $expect = '此电脑' }
    for ($i = 1; $i -le 3; $i++) {
        $fg = [CabinCapture]::ForceForeground($Hwnd)
        Start-Sleep -Milliseconds 300
        $addr = Focus-AddressBar $Hwnd
        [CabinCapture]::Combo(@(0x11, 0x41))
        Start-Sleep -Milliseconds 150
        [CabinCapture]::Text($Path)
        Start-Sleep -Milliseconds 350
        $typed = ''
        if ($null -ne $addr) {
            try { $typed = $addr.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value } catch { }
        }
        Write-Log ("  地址栏输入：{0}（前台={1}）" -f $typed, $fg)
        [CabinCapture]::Combo(@(0x0D))
        Start-Sleep -Milliseconds 1800
        $title = Get-WindowTitle $Hwnd
        if ($title -like "*$expect*") { return }
        Write-Log ("  导航第 {0} 次未生效（标题：{1}），重试" -f $i, $title)
        [void][CabinCapture]::ForceForeground($Hwnd)
        Start-Sleep -Milliseconds 700
    }
    throw ("导航失败：{0}（标题：{1}）" -f $Path, (Get-WindowTitle $Hwnd))
}

# ---------------------------------------------------------------- 抓图

function Get-PopupWindows([IntPtr]$Hwnd) {
    $procId = [CabinCapture]::PidOf($Hwnd)
    $wins = New-Object System.Collections.ArrayList
    foreach ($h in [CabinCapture]::VisibleTopWindows()) {
        if ($h -eq $Hwnd) { continue }
        if ([CabinCapture]::PidOf($h) -ne $procId) { continue }
        $cls = [CabinCapture]::ClassOf($h)
        if ($cls -match 'Popup|#32768') {
            $r = [CabinCapture]::WindowRect($h)
            if (($r.right - $r.left) -gt 20 -and ($r.bottom - $r.top) -gt 20) {
                [void]$wins.Add($h)
            }
        }
    }
    return ,$wins
}

function Save-Bitmap($Bitmap, [string]$Path) {
    if ($null -eq $Bitmap) { return $false }
    $Bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    return $true
}

function Capture-Scenario([IntPtr]$Hwnd, [string]$Id, [string]$Slug, [bool]$WithPopup) {
    [void][CabinCapture]::ForceForeground($Hwnd)
    Start-Sleep -Milliseconds 350

    $winRect = [CabinCapture]::WindowRect($Hwnd)
    $clientRect = [CabinCapture]::ClientRect($Hwnd)
    $origin = [CabinCapture]::ClientOrigin($Hwnd)
    $winW = $winRect.right - $winRect.left
    $winH = $winRect.bottom - $winRect.top

    # 主窗口一律 PrintWindow：本机屏幕抓取拿不到合成后的窗口。
    $full = [CabinCapture]::Print($Hwnd)
    $popupBitmaps = New-Object System.Collections.ArrayList
    $popupRects = New-Object System.Collections.ArrayList

    if ($WithPopup) {
        foreach ($pw in (Get-PopupWindows $Hwnd)) {
            $pr = [CabinCapture]::WindowRect($pw)
            $pb = [CabinCapture]::PrintSmart($pw)
            if ($null -ne $pb) {
                [void]$popupBitmaps.Add($pb)
                [void]$popupRects.Add($pr)
            }
        }
    }

    $base = "$Id-$Slug"
    $fullPath = Join-Path $OutDir "$base-full.png"
    $clientPath = Join-Path $OutDir "$base-client.png"

    $client = $null
    $cw = [int]$clientRect.right
    $ch = [int]$clientRect.bottom
    if ($null -ne $full) {
        # 把弹出菜单直接贴回整窗图，client 里也能看到菜单。
        if ($popupBitmaps.Count -gt 0) {
            $g = [System.Drawing.Graphics]::FromImage($full)
            $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
            for ($i = 0; $i -lt $popupBitmaps.Count; $i++) {
                $r = $popupRects[$i]
                $g.DrawImageUnscaled($popupBitmaps[$i], $r.left - $winRect.left, $r.top - $winRect.top)
            }
            $g.Dispose()
        }
        [void](Save-Bitmap $full $fullPath)
        $ox = $origin.x - $winRect.left
        $oy = $origin.y - $winRect.top
        if ($ox -ge 0 -and $oy -ge 0 -and ($ox + $cw) -le $full.Width -and ($oy + $ch) -le $full.Height) {
            $crop = New-Object System.Drawing.Rectangle $ox, $oy, $cw, $ch
            $client = $full.Clone($crop, $full.PixelFormat)
            [void](Save-Bitmap $client $clientPath)
        }
    }

    $popupPath = ''
    if ($popupBitmaps.Count -gt 0) {
        $left = $popupRects[0].left; $top = $popupRects[0].top
        $right = $popupRects[0].right; $bottom = $popupRects[0].bottom
        for ($i = 1; $i -lt $popupRects.Count; $i++) {
            $r = $popupRects[$i]
            $left = [math]::Min($left, $r.left); $top = [math]::Min($top, $r.top)
            $right = [math]::Max($right, $r.right); $bottom = [math]::Max($bottom, $r.bottom)
        }
        $pop = New-Object System.Drawing.Bitmap ($right - $left), ($bottom - $top), ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $g = [System.Drawing.Graphics]::FromImage($pop)
        $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
        for ($i = 0; $i -lt $popupBitmaps.Count; $i++) {
            $r = $popupRects[$i]
            $g.DrawImageUnscaled($popupBitmaps[$i], $r.left - $left, $r.top - $top)
        }
        $g.Dispose()
        $popupPath = Join-Path $OutDir "$base-popup.png"
        [void](Save-Bitmap $pop $popupPath)
        $pop.Dispose()
    }
    foreach ($pb in $popupBitmaps) { $pb.Dispose() }
    if ($null -ne $client) { $client.Dispose() }
    if ($null -ne $full) { $full.Dispose() }

    $dpi = [CabinCapture]::GetDpiForWindow($Hwnd)
    $popupName = ''
    if ($popupPath) { $popupName = Split-Path $popupPath -Leaf }
    return [pscustomobject]@{
        id = $Id
        slug = $Slug
        dpi = $dpi
        client = @($cw, $ch)
        full = @($winW, $winH)
        files = @(
            (Split-Path $clientPath -Leaf),
            (Split-Path $fullPath -Leaf),
            $popupName
        )
        status = (Get-StatusText $Hwnd)
        tabs = (Get-TabCount $Hwnd)
        activeTab = (Get-ActiveTab $Hwnd)
        cutEnabled = (Get-CutEnabled $Hwnd)
        view = (Get-ViewEvidence $Hwnd)
    }
}

# ---------------------------------------------------------------- 主流程

$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $root
if (-not [System.IO.Path]::IsPathRooted($OutDir)) { $OutDir = Join-Path $root $OutDir }
if (-not [System.IO.Path]::IsPathRooted($Fixture)) { $Fixture = Join-Path $root $Fixture }
if (-not (Test-Path $Fixture)) { throw "fixture 不存在：$Fixture" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
# 空目录场景需要 08-空目录；fixture 脚本只在 bash 下生成，这里补一个。
$emptyDir = Join-Path $Fixture '08-空目录'
New-Item -ItemType Directory -Force -Path $emptyDir | Out-Null

$cw = 1280; $ch = 800
if ($Client -match '^(\d+)x(\d+)$') { $cw = [int]$Matches[1]; $ch = [int]$Matches[2] }

$before = [System.Collections.ArrayList]::new()
foreach ($h in Get-CabinetList) { [void]$before.Add($h) }

Write-Log "打开新的资源管理器窗口"
Start-Process explorer.exe -ArgumentList '/n' | Out-Null
$hwnd = Find-NewCabinet $before
if ($hwnd -eq [IntPtr]::Zero) { throw '等不到新的资源管理器窗口' }
[void][CabinCapture]::ForceForeground($hwnd)
[CabinCapture]::SizeClient($hwnd, $cw, $ch)
Start-Sleep -Milliseconds 1500

$shots = @(
    @{ id = 'A01'; slug = 'this-pc'; path = 'shell:MyComputerFolder'; view = 'details'; popup = $false; note = '此电脑，详细信息视图' },
    @{ id = 'A02'; slug = 'details-view'; path = (Join-Path $Fixture '01-常规'); view = 'details'; popup = $false; note = '常规文件夹，无选中' },
    @{ id = 'A03'; slug = 'empty-folder'; path = $emptyDir; view = 'details'; popup = $false; note = '空目录空态' },
    @{ id = 'D01'; slug = 'large-icons'; path = (Join-Path $Fixture '03-图标矩阵'); view = 'large'; popup = $false; note = '图标矩阵，大图标' },
    @{ id = 'D02'; slug = 'list-view'; path = (Join-Path $Fixture '02-命名边界'); view = 'list'; popup = $false; note = '命名边界，列表视图' },
    @{ id = 'D06'; slug = 'thumbs'; path = (Join-Path $Fixture '04-缩略图'); view = 'large'; popup = $false; note = '真实缩略图，大图标' },
    @{ id = 'D05'; slug = 'row-selected'; path = (Join-Path $Fixture '01-常规'); view = 'details'; select = '产品截图.jpg'; popup = $false; note = '单行选中' },
    @{ id = 'E01'; slug = 'multi-select'; path = (Join-Path $Fixture '01-常规'); view = 'details'; multi = @('产品截图.jpg', '海报竖版.jpg', '会议白板.jpg'); popup = $false; note = '三行多选' },
    @{ id = 'E02'; slug = 'inline-rename'; path = (Join-Path $Fixture '01-常规'); view = 'details'; select = '产品截图.jpg'; press = @(0x71); popup = $false; note = '就地重命名（F2）' },
    @{ id = 'A05'; slug = 'tabs'; path = (Join-Path $Fixture '01-常规'); view = 'details'; tabs = $true; popup = $false; note = '两个标签，第一个激活' },
    @{ id = 'A06'; slug = 'restored'; path = (Join-Path $Fixture '01-常规'); view = 'details'; popup = $false; note = '还原态窗口' },
    @{ id = 'A06'; slug = 'maximized'; path = (Join-Path $Fixture '01-常规'); view = 'details'; maximize = $true; popup = $false; note = '最大化窗口' },
    @{ id = 'B02'; slug = 'single-selected'; path = (Join-Path $Fixture '01-常规'); view = 'details'; select = '产品截图.jpg'; popup = $false; note = '单选文件的命令栏' },
    @{ id = 'B03'; slug = 'all-selected'; path = (Join-Path $Fixture '01-常规'); view = 'details'; all = $true; popup = $false; note = '全选' },
    @{ id = 'B04'; slug = 'narrow-900dip'; path = (Join-Path $Fixture '01-常规'); view = 'details'; narrow = 900; popup = $false; note = '900 DIP 窄窗' },
    @{ id = 'B07'; slug = 'search-results'; path = (Join-Path $Fixture '01-常规'); view = 'details'; search = 'README'; popup = $false; note = '搜索 README 的结果' },
    @{ id = 'A03'; slug = 'preview-pane'; path = (Join-Path $Fixture '04-缩略图'); view = 'details'; select = '照片-01.jpg'; preview = $true; popup = $false; note = '预览窗格，选中 JPEG' },
    @{ id = 'A04'; slug = 'details-pane'; path = (Join-Path $Fixture '01-常规'); view = 'details'; select = '产品截图.jpg'; details = $true; popup = $false; note = '详细信息窗格，选中 JPEG' },
    @{ id = 'D03'; slug = 'details-name-ascending'; path = (Join-Path $Fixture '01-常规'); view = 'details'; sortName = $true; popup = $false; note = '名称升序' },
    @{ id = 'D04'; slug = 'row-hover'; path = (Join-Path $Fixture '01-常规'); view = 'details'; hover = 3; popup = $false; note = '第三行悬停' },
    @{ id = 'E06'; slug = 'address-edit'; path = (Join-Path $Fixture '01-常规'); view = 'details'; address = $true; popup = $false; note = 'Ctrl+L 地址栏编辑态' },
    @{ id = 'E06'; slug = 'address-suggestions'; path = (Join-Path $Fixture '01-常规'); view = 'details'; address = $true; suggest = (Join-Path $Fixture '01-'); popup = $true; note = '地址栏补全建议' },
    @{ id = 'B08'; slug = 'more-menu'; path = (Join-Path $Fixture '01-常规'); view = 'details'; menu = '更多选项'; popup = $true; note = '「…」溢出菜单' },
    @{ id = 'F02'; slug = 'sort-menu'; path = (Join-Path $Fixture '01-常规'); view = 'details'; menu = '排序'; popup = $true; note = '排序菜单' },
    @{ id = 'F03'; slug = 'view-menu'; path = (Join-Path $Fixture '01-常规'); view = 'details'; menu = '查看'; popup = $true; note = '查看菜单' },
    @{ id = 'F04'; slug = 'new-menu'; path = (Join-Path $Fixture '01-常规'); view = 'details'; menu = '新建'; popup = $true; note = '新建菜单' }
)

$onlyList = @()
if ($Only) { $onlyList = $Only.Split(',') | ForEach-Object { $_.Trim().ToUpperInvariant() } }

$metas = New-Object System.Collections.ArrayList
$failed = New-Object System.Collections.ArrayList
foreach ($s in $shots) {
    if ($onlyList.Count -gt 0 -and -not ($onlyList -contains $s.id)) { continue }
    Write-Log ("{0} {1}" -f $s.id, $s.slug)
    try {
    [void][CabinCapture]::ForceForeground($hwnd)
    [CabinCapture]::Combo(@(0x1B))
    Navigate-To $hwnd $s.path

    # 导航会把窗口恢复成原来的最大化 / 尺寸，先定视图再定尺寸；
    # 900 DIP 时状态栏可能收起视图单选，视图要在正常宽度下切。
    if ($s.view) { Set-View $hwnd $s.view }
    if ($s.narrow) {
        [CabinCapture]::SizeClient($hwnd, $s.narrow, $ch)
    } else {
        [CabinCapture]::SizeClient($hwnd, $cw, $ch)
    }
    Start-Sleep -Milliseconds 450

    if ($s.multi) {
        $first = $true
        foreach ($name in $s.multi) {
            $item = Find-ListItem (Get-ShellElements $hwnd) $name
            if ($null -eq $item) { throw "找不到文件项「$name」" }
            if ($first) {
                $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
                $first = $false
            } else {
                $item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).AddToSelection()
            }
        }
        $item.SetFocus()
        Start-Sleep -Milliseconds 450
    } elseif ($s.select) {
        [void](Select-Item $hwnd $s.select)
    } elseif ($s.all) {
        Select-AllItems $hwnd
    }

    if ($s.tabs) {
        [CabinCapture]::Combo(@(0x11, 0x54))
        Start-Sleep -Milliseconds 700
        Navigate-To $hwnd (Join-Path $Fixture '03-图标矩阵')
        [void](Select-FirstTab $hwnd)
        Start-Sleep -Milliseconds 500
    }

    if ($s.preview) {
        [CabinCapture]::Combo(@(0x12, 0x50))   # Alt+P
        Start-Sleep -Milliseconds 900
    }
    if ($s.details) {
        # 1280 DIP 下命令栏会把「详细信息」收进溢出菜单，用系统快捷键最稳。
        [CabinCapture]::Combo(@(0x12, 0x10, 0x50))
        Start-Sleep -Milliseconds 900
    }
    if ($s.sortName) {
        $header = Find-ElementByName (Get-ShellElements $hwnd) '名称'
        if ($null -ne $header) { [void](Invoke-Element $header); Start-Sleep -Milliseconds 500 }
    }
    if ($s.hover -and $s.hover -gt 0) {
        $items = @()
        foreach ($e in (Get-ShellElements $hwnd)) {
            if ($e.Current.ControlType.ProgrammaticName -eq 'ControlType.ListItem') { $items += $e }
        }
        if ($items.Count -ge $s.hover) {
            $r = $items[$s.hover - 1].Current.BoundingRectangle
            [void][CabinCapture]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
            Start-Sleep -Milliseconds 900
        }
    }
    if ($s.address) {
        [CabinCapture]::Combo(@(0x11, 0x4C))
        Start-Sleep -Milliseconds 500
        if ($s.suggest) {
            [CabinCapture]::Text($s.suggest)
            Start-Sleep -Milliseconds 1100
        }
    }
    if ($s.search) {
        [CabinCapture]::Combo(@(0x11, 0x45))   # Ctrl+E
        Start-Sleep -Milliseconds 400
        [CabinCapture]::Text($s.search)
        Start-Sleep -Milliseconds 300
        [CabinCapture]::Combo(@(0x0D))
        Start-Sleep -Milliseconds 1800
    }
    if ($s.menu) {
        Open-CommandMenu $hwnd $s.menu
    }
    if ($s.classicMenu) {
        [CabinCapture]::Combo(@(0x10, 0x79))   # Shift+F10
        Start-Sleep -Milliseconds 1000
    }
    if ($s.menuKey) {
        [CabinCapture]::Combo(@(0x5D))   # 菜单键：Win11 简洁菜单
        Start-Sleep -Milliseconds 1000
    }
    if ($s.press) {
        [CabinCapture]::Combo($s.press)
        Start-Sleep -Milliseconds 700
    }
    if ($s.maximize) {
        [void][CabinCapture]::ShowWindow($hwnd, 3)
        Start-Sleep -Milliseconds 800
    }

    $m = Capture-Scenario $hwnd $s.id $s.slug $s.popup
    $m | Add-Member -NotePropertyName note -NotePropertyValue $s.note
    $m | Add-Member -NotePropertyName path -NotePropertyValue $s.path
    [void]$metas.Add($m)
    Write-Log ("  状态栏：{0}" -f $m.status)

    # 收尾：关掉菜单、取消重命名 / 选中、恢复窗口
    [CabinCapture]::Combo(@(0x1B))
    Start-Sleep -Milliseconds 250
    if ($s.preview) {
        [CabinCapture]::Combo(@(0x12, 0x50))
        Start-Sleep -Milliseconds 700
    }
    if ($s.details) {
        [CabinCapture]::Combo(@(0x12, 0x10, 0x50))
        Start-Sleep -Milliseconds 700
    }
    Reset-Tabs $hwnd
    if ($s.maximize) {
        [void][CabinCapture]::ShowWindow($hwnd, 9)
        Start-Sleep -Milliseconds 500
    }
    if ($s.narrow) {
        [CabinCapture]::SizeClient($hwnd, $cw, $ch)
        Start-Sleep -Milliseconds 400
    }
    } catch {
        Write-Log ("  失败：{0}" -f $_.Exception.Message)
        [void]$failed.Add([pscustomobject]@{ id = $s.id; slug = $s.slug; note = $s.note; error = $_.Exception.Message })
        [void][CabinCapture]::ForceForeground($hwnd)
        [CabinCapture]::Combo(@(0x1B))
        Start-Sleep -Milliseconds 250
        Reset-Tabs $hwnd
        if ($s.maximize) { [void][CabinCapture]::ShowWindow($hwnd, 9); Start-Sleep -Milliseconds 500 }
        if ($s.narrow) { [CabinCapture]::SizeClient($hwnd, $cw, $ch); Start-Sleep -Milliseconds 400 }
    }
}

# ---------------------------------------------------------------- meta

$version = [System.Environment]::OSVersion.Version
$applied = 96
try { $applied = (Get-ItemProperty 'HKCU:\Control Panel\Desktop\WindowMetrics' -Name AppliedDPI).AppliedDPI } catch { }
$adv = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$hideExt = 0; $showHidden = 0
try { $hideExt = (Get-ItemProperty $adv -Name HideFileExt).HideFileExt } catch { }
try { $showHidden = (Get-ItemProperty $adv -Name Hidden).Hidden } catch { }

$themeName = 'light'
if ((Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize').AppsUseLightTheme -ne 1) { $themeName = 'dark' }

$meta = [pscustomobject]@{
    os = ('{0}.{1}.{2}' -f $version.Major, $version.Minor, $version.Build)
    dpi = $applied
    scaling = ('{0}%' -f [int][math]::Round($applied / 96.0 * 100))
    theme = $themeName
    language = (Get-WinSystemLocale).Name
    clientDip = "$cw`x$ch"
    note = 'Win11 设备实拍；客户区 1280x800 DIP，像素尺寸随系统缩放。使用 tools/shot/capture-win11.ps1 采集。'
    explorer_settings = [pscustomobject]@{
        hideKnownExtensions = ($hideExt -eq 1)
        showHiddenFiles = ($showHidden -eq 1)
    }
    shots = @($metas)
    failed = @($failed)
}
$metaPath = Join-Path $OutDir 'meta.json'
($meta | ConvertTo-Json -Depth 6) | Set-Content -Encoding UTF8 $metaPath
Write-Log ("完成 {0} 张，失败 {1} 张，meta: {2}" -f $metas.Count, $failed.Count, $metaPath)

if (-not $KeepOpen) {
    [void][CabinCapture]::ForceForeground($hwnd)
    [CabinCapture]::Combo(@(0x12, 0x73))   # Alt+F4
    Start-Sleep -Milliseconds 600
}
