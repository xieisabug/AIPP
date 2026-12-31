# Render synthetic 1280x720 Windows desktop / app screenshots for hard CUA benchmark cases.
# Uses built-in .NET System.Drawing (zero external dependencies, crisp Microsoft YaHei Chinese text).
param(
    [Parameter(Mandatory)][string]$SpecFile
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$spec = Get-Content -LiteralPath $SpecFile -Raw -Encoding UTF8 | ConvertFrom-Json

function New-Color([string]$hex) {
    if ($hex.StartsWith('#')) { $hex = $hex.Substring(1) }
    if ($hex.Length -eq 8) {
        return [System.Drawing.Color]::FromArgb(
            [Convert]::ToInt32($hex.Substring(0,2),16),
            [Convert]::ToInt32($hex.Substring(2,2),16),
            [Convert]::ToInt32($hex.Substring(4,2),16),
            [Convert]::ToInt32($hex.Substring(6,2),16)
        )
    }
    return [System.Drawing.Color]::FromArgb(
        255,
        [Convert]::ToInt32($hex.Substring(0,2),16),
        [Convert]::ToInt32($hex.Substring(2,2),16),
        [Convert]::ToInt32($hex.Substring(4,2),16)
    )
}

function Save-Jpeg($bmp, [string]$path) {
    $dir = Split-Path -Parent $path
    if ($dir -and !(Test-Path $dir)) { [void][IO.Directory]::CreateDirectory($dir) }
    $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
    $encParams = New-Object System.Drawing.Imaging.EncoderParameters 1
    $encParams.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Quality), 88L
    $bmp.Save($path, $codec, $encParams)
}

$W = 1280
$H = 720
function Nx([double]$v) { return [int][Math]::Round($v * $W / 1000.0) }
function Ny([double]$v) { return [int][Math]::Round($v * $H / 1000.0) }

foreach ($img in $spec.images) {
    $bmp = New-Object System.Drawing.Bitmap $W, $H
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit

    $bg = if ($img.bg) { New-Color $img.bg } else { New-Color '#1E2430' }
    $g.Clear($bg)

    # Optional Windows taskbar at bottom (y=945..1000)
    if ($img.taskbar -ne $false) {
        $tbBrush = New-Object System.Drawing.SolidBrush (New-Color '#161A23')
        $g.FillRectangle($tbBrush, 0, (Ny 945), $W, $H - (Ny 945))
        $tbBrush.Dispose()
        $tbFont = New-Object System.Drawing.Font 'Microsoft YaHei', 12
        $tbText = New-Object System.Drawing.SolidBrush (New-Color '#CBD5E1')
        $g.DrawString('开始   搜索   文件资源管理器   Chrome', $tbFont, $tbText, (Nx 320), (Ny 960))
        $g.DrawString('20:15  2026/12/31', $tbFont, $tbText, (Nx 885), (Ny 960))
        $tbFont.Dispose()
        $tbText.Dispose()
    }

    foreach ($el in $img.elements) {
        $kind = $el.kind
        if ($kind -eq 'rect') {
            $x = Nx $el.x; $y = Ny $el.y; $w2 = Nx $el.w; $h2 = Ny $el.h
            if ($el.fill) {
                $br = New-Object System.Drawing.SolidBrush (New-Color $el.fill)
                $g.FillRectangle($br, $x, $y, $w2, $h2)
                $br.Dispose()
            }
            if ($el.stroke) {
                $sw = if ($el.width) { [float]$el.width } else { 2.0 }
                $pen = New-Object System.Drawing.Pen (New-Color $el.stroke), $sw
                $g.DrawRectangle($pen, $x, $y, $w2, $h2)
                $pen.Dispose()
            }
        }
        elseif ($kind -eq 'circle') {
            $cx = Nx $el.cx; $cy = Ny $el.cy; $r = Nx $el.r
            if ($el.fill) {
                $br = New-Object System.Drawing.SolidBrush (New-Color $el.fill)
                $g.FillEllipse($br, $cx - $r, $cy - $r, $r * 2, $r * 2)
                $br.Dispose()
            }
            if ($el.stroke) {
                $sw = if ($el.width) { [float]$el.width } else { 3.0 }
                $pen = New-Object System.Drawing.Pen (New-Color $el.stroke), $sw
                $g.DrawEllipse($pen, $cx - $r, $cy - $r, $r * 2, $r * 2)
                $pen.Dispose()
            }
        }
        elseif ($kind -eq 'arrow') {
            $x1 = Nx $el.x1; $y1 = Ny $el.y1; $x2 = Nx $el.x2; $y2 = Ny $el.y2
            $sw = if ($el.width) { [float]$el.width } else { 4.0 }
            $pen = New-Object System.Drawing.Pen (New-Color $el.color), $sw
            $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::ArrowAnchor
            $g.DrawLine($pen, $x1, $y1, $x2, $y2)
            $pen.Dispose()
        }
        elseif ($kind -eq 'text') {
            $sz = if ($el.size) { [float]$el.size } else { 15.0 }
            $style = if ($el.bold) { [System.Drawing.FontStyle]::Bold } else { [System.Drawing.FontStyle]::Regular }
            $font = New-Object System.Drawing.Font 'Microsoft YaHei', $sz, $style
            $br = New-Object System.Drawing.SolidBrush (New-Color $(if ($el.color) { $el.color } else { '#F1F5F9' }))
            $x = Nx $el.x; $y = Ny $el.y
            if ($el.w) {
                $rectF = New-Object System.Drawing.RectangleF $x, $y, (Nx $el.w), $(if ($el.h) { Ny $el.h } else { 300 })
                $g.DrawString([string]$el.text, $font, $br, $rectF)
            } else {
                $g.DrawString([string]$el.text, $font, $br, $x, $y)
            }
            $font.Dispose()
            $br.Dispose()
        }
        elseif ($kind -eq 'button') {
            # Centered at (cx, cy) with normalized width w, height h
            $bx = Nx ($el.cx - $el.w / 2.0)
            $by = Ny ($el.cy - $el.h / 2.0)
            $bw = Nx $el.w
            $bh = Ny $el.h
            $fillHex = if ($el.fill) { $el.fill } else { '#2563EB' }
            $br = New-Object System.Drawing.SolidBrush (New-Color $fillHex)
            $g.FillRectangle($br, $bx, $by, $bw, $bh)
            $br.Dispose()
            if ($el.stroke) {
                $pen = New-Object System.Drawing.Pen (New-Color $el.stroke), 2
                $g.DrawRectangle($pen, $bx, $by, $bw, $bh)
                $pen.Dispose()
            }
            $sz = if ($el.size) { [float]$el.size } else { 14.0 }
            $font = New-Object System.Drawing.Font 'Microsoft YaHei', $sz, ([System.Drawing.FontStyle]::Bold)
            $tbr = New-Object System.Drawing.SolidBrush (New-Color $(if ($el.color) { $el.color } else { '#FFFFFF' }))
            $sf = New-Object System.Drawing.StringFormat
            $sf.Alignment = [System.Drawing.StringAlignment]::Center
            $sf.LineAlignment = [System.Drawing.StringAlignment]::Center
            $rf = New-Object System.Drawing.RectangleF $bx, $by, $bw, $bh
            $g.DrawString([string]$el.label, $font, $tbr, $rf, $sf)
            $sf.Dispose(); $font.Dispose(); $tbr.Dispose()
        }
        elseif ($kind -eq 'noise_blur') {
            # Unreadable pixelated noise block to simulate obscured/unreadable text even at native res
            $x = Nx $el.x; $y = Ny $el.y; $w2 = Nx $el.w; $h2 = Ny $el.h
            $rng = New-Object System.Random 42
            $step = 10
            for ($yy = $y; $yy -lt ($y + $h2); $yy += $step) {
                for ($xx = $x; $xx -lt ($x + $w2); $xx += $step) {
                    $v = $rng.Next(60, 175)
                    $c = [System.Drawing.Color]::FromArgb(255, $v, ($v - 15), ($v - 15))
                    $br = New-Object System.Drawing.SolidBrush $c
                    $g.FillRectangle($br, $xx, $yy, $step, $step)
                    $br.Dispose()
                }
            }
        }
    }

    Save-Jpeg $bmp $img.path
    $g.Dispose()
    $bmp.Dispose()
}
Write-Output ("Rendered " + $spec.images.Count + " screenshots")
