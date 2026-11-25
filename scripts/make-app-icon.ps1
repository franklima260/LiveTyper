<#
.SYNOPSIS
  Makes the app icon from the tray image: assets\app-icon.png (256 px, for Linux desktop files)
  and assets\livetyper.ico (16 to 256 px, embedded in the Windows exe).

.DESCRIPTION
  The tray image (assets\tray-icon.png, white) is drawn centered on a rounded square in the
  Scratch Pad colors (background #17171c, border #34343d), so the icon shows on light and dark
  backgrounds. Run it again after the tray image changes.
#>
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $PSScriptRoot
$glyph = [System.Drawing.Image]::FromFile((Join-Path $root "assets\tray-icon.png"))

function New-IconBitmap([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.Clear([System.Drawing.Color]::Transparent)
    $inset = [Math]::Max(0.5, $size / 64.0)
    $box = $size - 2 * $inset
    $radius = $box * 0.22
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = 2 * $radius
    $path.AddArc($inset, $inset, $d, $d, 180, 90)
    $path.AddArc($inset + $box - $d, $inset, $d, $d, 270, 90)
    $path.AddArc($inset + $box - $d, $inset + $box - $d, $d, $d, 0, 90)
    $path.AddArc($inset, $inset + $box - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    $fill = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 0x17, 0x17, 0x1c))
    $g.FillPath($fill, $path)
    if ($size -ge 24) {
        $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 0x34, 0x34, 0x3d)), ([Math]::Max(1.0, $size / 48.0))
        $g.DrawPath($pen, $path)
        $pen.Dispose()
    }
    # The glyph fills most of the square; at 16 px it needs all the room it can get.
    $scale = if ($size -le 20) { 0.92 } else { 0.78 }
    $side = $size * $scale
    $offset = ($size - $side) / 2
    $g.DrawImage($glyph, [System.Drawing.RectangleF]::new($offset, $offset, $side, $side))
    $fill.Dispose(); $path.Dispose(); $g.Dispose()
    $bmp
}

function Get-PngBytes($bmp) {
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bytes = $ms.ToArray(); $ms.Dispose()
    # The comma keeps PowerShell from unrolling the byte array into the pipeline.
    ,$bytes
}

$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$images = foreach ($s in $sizes) { $b = New-IconBitmap $s; [pscustomobject]@{ Size = $s; Png = (Get-PngBytes $b) }; $b.Dispose() }

$big = New-IconBitmap 256
$big.Save((Join-Path $root "assets\app-icon.png"), [System.Drawing.Imaging.ImageFormat]::Png)
$big.Dispose()

# ICO with PNG-compressed entries (Windows Vista and later).
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$images.Count)
$offset = 6 + 16 * $images.Count
foreach ($img in $images) {
    $dim = if ($img.Size -ge 256) { 0 } else { $img.Size }
    $w.Write([byte]$dim); $w.Write([byte]$dim); $w.Write([byte]0); $w.Write([byte]0)
    $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$img.Png.Length); $w.Write([uint32]$offset)
    $offset += $img.Png.Length
}
foreach ($img in $images) { $w.Write([byte[]]$img.Png) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path $root "assets\livetyper.ico"), $out.ToArray())
$w.Dispose(); $glyph.Dispose()
"assets\app-icon.png and assets\livetyper.ico written ($($sizes -join ', ') px)"
