<#
.SYNOPSIS
    生成 Cabin 的应用图标：多尺寸 ICO + MSIX 图片资产。
.DESCRIPTION
    照着系统「文件资源管理器」的图标画：黄色文件夹（背板 + 顶标签）+ 蓝色前板。
    只用 .NET Framework 自带的 GDI+（System.Drawing），不引第三方库。
    输出：
      crates/ui/assets/cabin.ico   —— 16/24/32/48/64/128/256 七档 PNG 压缩
      packaging/Assets/*.png       —— MSIX 清单引用的磁贴 / 商店 / 启动画面
    改了配色或形状后重新跑一次，再把生成的资源一起提交。
.EXAMPLE
    ./tools/msix/make-icon.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = if ($PSScriptRoot) {
    (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
} else {
    (Get-Location).Path
}

# C# 5 语法（Windows PowerShell 5.1 的 Add-Type 用的是旧编译器）：
# 不用插值字符串、不用表达式体成员。
$source = @'
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;

public static class CabinIcon
{
    // 所有形状都按 1024 的画布写，渲染时整体缩放，改尺寸不用重算坐标。
    const float Design = 1024f;

    public static void Generate(string icoPath, string assetsDir)
    {
        string icoDir = Path.GetDirectoryName(icoPath);
        if (!String.IsNullOrEmpty(icoDir)) Directory.CreateDirectory(icoDir);
        Directory.CreateDirectory(assetsDir);

        // 先按 2 倍超采样画一张母图，再逐档降采样：小尺寸的圆角和描边才不毛糙。
        using (Bitmap master = Render(2048))
        {
            WriteIco(master, icoPath);

            SaveScaled(master, Path.Combine(assetsDir, "StoreLogo.png"), 50, 50, 0.90);
            SaveScaled(master, Path.Combine(assetsDir, "Square44x44Logo.png"), 44, 44, 0.92);
            SaveScaled(master, Path.Combine(assetsDir, "Square150x150Logo.png"), 150, 150, 0.60);
            SaveScaled(master, Path.Combine(assetsDir, "Wide310x150Logo.png"), 310, 150, 0.78);
            SaveScaled(master, Path.Combine(assetsDir, "SplashScreen.png"), 620, 300, 0.55);

            int[] targetSizes = new int[] { 16, 24, 32, 48 };
            for (int i = 0; i < targetSizes.Length; i++)
            {
                int size = targetSizes[i];
                SaveScaled(master, Path.Combine(assetsDir, "Square44x44Logo.targetsize-" + size + ".png"), size, size, 1.0);
                SaveScaled(master, Path.Combine(assetsDir, "Square44x44Logo.altform-unplated_targetsize-" + size + ".png"), size, size, 1.0);
            }
        }
    }

    static Bitmap Render(int pixels)
    {
        float scale = pixels / Design;
        Bitmap bmp = new Bitmap(pixels, pixels, PixelFormat.Format32bppArgb);
        using (Graphics g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.CompositingQuality = CompositingQuality.HighQuality;
            g.Clear(Color.Transparent);
            g.ScaleTransform(scale, scale);

            Color yellowTop = Color.FromArgb(255, 255, 216, 95);
            Color yellowBottom = Color.FromArgb(255, 239, 160, 29);
            Color blueTop = Color.FromArgb(255, 52, 130, 214);
            Color blueBottom = Color.FromArgb(255, 14, 74, 148);

            // 顶标签先画、再用背板盖住它的下沿，两者用同一渐变，接缝只在描边处。
            using (GraphicsPath tab = Rounded(64, 96, 380, 240, 56))
            using (GraphicsPath body = Rounded(64, 176, 896, 752, 88))
            using (LinearGradientBrush yellow = Gradient(96, 928, yellowTop, yellowBottom))
            using (Pen yellowPen = Stroke(Color.FromArgb(255, 214, 141, 18), 10))
            {
                g.FillPath(yellow, tab);
                g.DrawPath(yellowPen, tab);
                g.FillPath(yellow, body);
                g.DrawPath(yellowPen, body);
            }

            // 蓝色前板：比背板窄一圈、贴在下半部，是原生资源管理器图标的辨识点。
            using (GraphicsPath front = Rounded(190, 660, 644, 260, 60))
            using (LinearGradientBrush blue = Gradient(660, 920, blueTop, blueBottom))
            using (Pen bluePen = Stroke(Color.FromArgb(255, 10, 60, 120), 8))
            {
                g.FillPath(blue, front);
                g.DrawPath(bluePen, front);
            }

            // 前板上沿的高光：只在大尺寸可见，小尺寸降采样后自然淡出。
            using (Pen shine = new Pen(Color.FromArgb(110, 170, 216, 250), 10))
            {
                shine.StartCap = LineCap.Round;
                shine.EndCap = LineCap.Round;
                g.DrawLine(shine, 236, 696, 788, 696);
            }
        }
        return bmp;
    }

    static GraphicsPath Rounded(float x, float y, float w, float h, float radius)
    {
        GraphicsPath path = new GraphicsPath();
        float d = radius * 2f;
        path.AddArc(x, y, d, d, 180, 90);
        path.AddArc(x + w - d, y, d, d, 270, 90);
        path.AddArc(x + w - d, y + h - d, d, d, 0, 90);
        path.AddArc(x, y + h - d, d, d, 90, 90);
        path.CloseFigure();
        return path;
    }

    static LinearGradientBrush Gradient(float top, float bottom, Color from, Color to)
    {
        RectangleF box = new RectangleF(0, top, Design, bottom - top);
        return new LinearGradientBrush(box, from, to, LinearGradientMode.Vertical);
    }

    static Pen Stroke(Color color, float width)
    {
        Pen pen = new Pen(color, width);
        pen.LineJoin = LineJoin.Round;
        return pen;
    }

    static void SaveScaled(Bitmap master, string path, int width, int height, double fill)
    {
        using (Bitmap canvas = new Bitmap(width, height, PixelFormat.Format32bppArgb))
        {
            using (Graphics g = Graphics.FromImage(canvas))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.CompositingQuality = CompositingQuality.HighQuality;
                g.Clear(Color.Transparent);
                int side = (int)Math.Round(Math.Min(width, height) * fill);
                int x = (width - side) / 2;
                int y = (height - side) / 2;
                g.DrawImage(master, new Rectangle(x, y, side, side));
            }
            canvas.Save(path, ImageFormat.Png);
        }
    }

    static void WriteIco(Bitmap master, string path)
    {
        int[] sizes = new int[] { 16, 24, 32, 48, 64, 128, 256 };
        byte[][] images = new byte[sizes.Length][];

        for (int i = 0; i < sizes.Length; i++)
        {
            int size = sizes[i];
            using (Bitmap bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb))
            {
                using (Graphics g = Graphics.FromImage(bmp))
                {
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                    g.CompositingQuality = CompositingQuality.HighQuality;
                    g.Clear(Color.Transparent);
                    g.DrawImage(master, new Rectangle(0, 0, size, size));
                }
                using (MemoryStream stream = new MemoryStream())
                {
                    bmp.Save(stream, ImageFormat.Png);
                    images[i] = stream.ToArray();
                }
            }
        }

        using (FileStream file = File.Create(path))
        using (BinaryWriter writer = new BinaryWriter(file))
        {
            writer.Write((ushort)0);
            writer.Write((ushort)1);
            writer.Write((ushort)sizes.Length);

            int offset = 6 + 16 * sizes.Length;
            for (int i = 0; i < sizes.Length; i++)
            {
                int size = sizes[i];
                // 256 在 ICONDIR 里写成 0。
                writer.Write((byte)(size >= 256 ? 0 : size));
                writer.Write((byte)(size >= 256 ? 0 : size));
                writer.Write((byte)0);
                writer.Write((byte)0);
                writer.Write((ushort)1);
                writer.Write((ushort)32);
                writer.Write((uint)images[i].Length);
                writer.Write((uint)offset);
                offset += images[i].Length;
            }
            for (int i = 0; i < images.Length; i++)
            {
                writer.Write(images[i]);
            }
        }
    }
}
'@

Add-Type -TypeDefinition $source -ReferencedAssemblies 'System.Drawing.dll'

$ico = Join-Path $root 'crates/ui/assets/cabin.ico'
$assets = Join-Path $root 'packaging/Assets'
[CabinIcon]::Generate($ico, $assets)

Write-Host "[cabin] 图标已生成：$ico" -ForegroundColor Green
Write-Host "[cabin] MSIX 图片资产：$assets" -ForegroundColor Green
