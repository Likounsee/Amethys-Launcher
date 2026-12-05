param(
    [Parameter(Mandatory = $true)]
    [string]$LauncherPath,
    [Parameter(Mandatory = $true)]
    [string]$OutputDir
)

$ErrorActionPreference = "Stop"

$LauncherPath = [System.IO.Path]::GetFullPath($LauncherPath)
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)
if (-not (Test-Path -LiteralPath $LauncherPath -PathType Leaf)) {
    throw "Launcher executable not found: $LauncherPath"
}
New-Item -ItemType Directory -Force $OutputDir | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Drawing.Drawing2D

function New-RoundedRectanglePath([float]$X, [float]$Y, [float]$Width, [float]$Height, [float]$Radius) {
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $diameter = $Radius * 2
    $path.AddArc($X, $Y, $diameter, $diameter, 180, 90)
    $path.AddArc($X + $Width - $diameter, $Y, $diameter, $diameter, 270, 90)
    $path.AddArc($X + $Width - $diameter, $Y + $Height - $diameter, $diameter, $diameter, 0, 90)
    $path.AddArc($X, $Y + $Height - $diameter, $diameter, $diameter, 90, 90)
    $path.CloseFigure()
    return $path
}

function New-Polygon([float[]]$Coordinates) {
    $points = [System.Drawing.PointF[]]::new($Coordinates.Length / 2)
    for ($i = 0; $i -lt $Coordinates.Length; $i += 2) {
        $points[$i / 2] = [System.Drawing.PointF]::new($Coordinates[$i], $Coordinates[$i + 1])
    }
    return ,$points
}

function Draw-AmethysIcon([int]$Size) {
    $bitmap = [System.Drawing.Bitmap]::new(
        $Size,
        $Size,
        [System.Drawing.Imaging.PixelFormat]::Format32bppArgb
    )
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $graphics.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
        $graphics.Clear([System.Drawing.Color]::Transparent)
        $graphics.ScaleTransform($Size / 256.0, $Size / 256.0)

        $background = New-RoundedRectanglePath 8 8 240 240 58
        $backgroundBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
            [System.Drawing.Rectangle]::new(8, 8, 240, 240),
            [System.Drawing.Color]::FromArgb(255, 23, 15, 39),
            [System.Drawing.Color]::FromArgb(255, 26, 16, 41),
            90.0
        )
        $graphics.FillPath($backgroundBrush, $background)
        $border = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(255, 158, 69, 242), 4.7)
        $graphics.DrawPath($border, $background)

        $facets = @(
            @{ P = (New-Polygon @(75,56, 93,105, 42,105)); A = "#DCC3F3"; B = "#9A6DD0" },
            @{ P = (New-Polygon @(75,56, 128,56, 93,105)); A = "#C495FB"; B = "#B385F5" },
            @{ P = (New-Polygon @(128,56, 163,105, 93,105)); A = "#B597DC"; B = "#9D76CB" },
            @{ P = (New-Polygon @(128,56, 181,56, 163,105)); A = "#A453F2"; B = "#9B4AE8" },
            @{ P = (New-Polygon @(181,56, 214,105, 163,105)); A = "#9A68D6"; B = "#6A3A9E" },
            @{ P = (New-Polygon @(42,105, 93,105, 128,216)); A = "#A051EF"; B = "#9448E8" },
            @{ P = (New-Polygon @(93,105, 163,105, 128,216)); A = "#9E78CB"; B = "#7A52AD" },
            @{ P = (New-Polygon @(163,105, 214,105, 128,216)); A = "#3E1F5F"; B = "#2F174F" }
        )
        foreach ($facet in $facets) {
            $bounds = [System.Drawing.RectangleF]::new(40, 55, 175, 162)
            $brush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
                $bounds,
                [System.Drawing.ColorTranslator]::FromHtml($facet.A),
                [System.Drawing.ColorTranslator]::FromHtml($facet.B),
                90.0
            )
            $graphics.FillPolygon($brush, $facet.P)
            $brush.Dispose()
        }

        $outline = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(245, 232, 215, 251), 3.0)
        $outline.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
        $outer = New-Polygon @(75,56, 181,56, 214,105, 128,216, 42,105)
        $graphics.DrawPolygon($outline, $outer)
        $graphics.DrawLine($outline, 42,105, 214,105)
        $graphics.DrawLine($outline, 75,56, 93,105)
        $graphics.DrawLine($outline, 93,105, 128,216)
        $graphics.DrawLine($outline, 128,56, 93,105)
        $graphics.DrawLine($outline, 128,56, 163,105)
        $graphics.DrawLine($outline, 181,56, 163,105)
        $graphics.DrawLine($outline, 163,105, 128,216)

        foreach ($resource in @($backgroundBrush, $background, $border, $outline)) {
            $resource.Dispose()
        }

        $stream = [System.IO.MemoryStream]::new()
        try {
            $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
            return ,$stream.ToArray()
        }
        finally {
            $stream.Dispose()
        }
    }
    finally {
        $graphics.Dispose()
        $bitmap.Dispose()
    }
}

# ICO stores one PNG image per resolution, keeping Windows Explorer/taskbar
# sharp at common DPI scales without relying on a rasterized single-size icon.
$sizes = @(16, 24, 32, 48, 64, 128, 256)
$frames = foreach ($size in $sizes) {
    [pscustomobject]@{
        Size = $size
        Bytes = (Draw-AmethysIcon $size)
    }
}

$iconPath = Join-Path $OutputDir "amethys.ico"
$iconStream = [System.IO.MemoryStream]::new()
$writer = [System.IO.BinaryWriter]::new($iconStream)
try {
    $writer.Write([UInt16]0)
    $writer.Write([UInt16]1)
    $writer.Write([UInt16]$frames.Count)
    $offset = 6 + (16 * $frames.Count)
    foreach ($frame in $frames) {
        $dimension = if ($frame.Size -eq 256) { [byte]0 } else { [byte]$frame.Size }
        $writer.Write($dimension)
        $writer.Write($dimension)
        $writer.Write([byte]0)
        $writer.Write([byte]0)
        $writer.Write([UInt16]1)
        $writer.Write([UInt16]32)
        $writer.Write([UInt32]$frame.Bytes.Length)
        $writer.Write([UInt32]$offset)
        $offset += $frame.Bytes.Length
    }
    foreach ($frame in $frames) {
        $writer.Write([byte[]]$frame.Bytes)
    }
    $writer.Flush()
    [System.IO.File]::WriteAllBytes($iconPath, $iconStream.ToArray())
}
finally {
    $writer.Dispose()
    $iconStream.Dispose()
}

# rcedit is pinned to a release tag and used only to add the Windows icon
# resource after linking; it is not part of the installed application.
$tempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$rceditDir = Join-Path $tempRoot "rcedit-v2.0.0"
$rceditPath = Join-Path $rceditDir "rcedit-x64.exe"
if (-not (Test-Path -LiteralPath $rceditPath -PathType Leaf)) {
    New-Item -ItemType Directory -Force $rceditDir | Out-Null
    $rceditUri = "https://github.com/electron/rcedit/releases/download/v2.0.0/rcedit-x64.exe"
    Invoke-WebRequest -Uri $rceditUri -OutFile $rceditPath
}
if ((Get-Item -LiteralPath $rceditPath).Length -lt 100KB) {
    throw "Downloaded rcedit binary is unexpectedly small."
}

$beforeLength = (Get-Item -LiteralPath $LauncherPath).Length
& $rceditPath $LauncherPath --set-icon $iconPath
if ($LASTEXITCODE -ne 0) {
    throw "Could not embed the Amethys icon into amethys-launcher.exe."
}
$afterLength = (Get-Item -LiteralPath $LauncherPath).Length
if ($afterLength -lt 1MB -or $afterLength -lt ($beforeLength / 2)) {
    throw "The launcher executable changed to an invalid size while embedding its icon."
}
Write-Host "Embedded Amethys icon into $LauncherPath"
