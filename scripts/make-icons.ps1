# Makes the icon files for the packages from assets\logo\icon.png. Only needed after that
# picture changes; the results are in the repository. Runs on Windows:
#
#   powershell -ExecutionPolicy Bypass -File scripts\make-icons.ps1

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$logo = Join-Path (Split-Path -Parent $PSScriptRoot) 'assets\logo'
$source = [System.Drawing.Image]::FromFile((Join-Path $logo 'icon.png'))

# The picture as a PNG file of `Size` by `Size` pixels.
function Get-Png {
    param([int]$Size)

    $bitmap = New-Object System.Drawing.Bitmap $Size, $Size
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.InterpolationMode = 'HighQualityBicubic'
    $graphics.PixelOffsetMode = 'HighQuality'
    $graphics.CompositingQuality = 'HighQuality'
    # Otherwise the edges get mixed with the nothing around the picture.
    $attributes = New-Object System.Drawing.Imaging.ImageAttributes
    $attributes.SetWrapMode('TileFlipXY')
    $area = New-Object System.Drawing.Rectangle 0, 0, $Size, $Size
    $graphics.DrawImage($source, $area, 0, 0, $source.Width, $source.Height, 'Pixel', $attributes)
    $graphics.Dispose()
    $stream = New-Object System.IO.MemoryStream
    $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    , $stream.ToArray()
}

try {
    # The sizes that Windows shows at its usual scales.
    $sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
    $pictures = @($sizes | ForEach-Object { , (Get-Png $_) })

    # An icon file is a list of the pictures and where they are, and then the pictures.
    $file = New-Object System.IO.MemoryStream
    $writer = New-Object System.IO.BinaryWriter $file
    $writer.Write([uint16]0)
    $writer.Write([uint16]1)
    $writer.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        # 0 stands for 256.
        $side = [byte]($sizes[$i] % 256)
        $writer.Write($side)
        $writer.Write($side)
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]32)
        $writer.Write([uint32]$pictures[$i].Length)
        $writer.Write([uint32]$offset)
        $offset += $pictures[$i].Length
    }
    foreach ($picture in $pictures) {
        $writer.Write([byte[]]$picture)
    }
    [System.IO.File]::WriteAllBytes((Join-Path $logo 'icon.ico'), $file.ToArray())

    # For the menus of Linux.
    foreach ($size in 48, 128, 256) {
        [System.IO.File]::WriteAllBytes((Join-Path $logo "icon-$size.png"), (Get-Png $size))
    }
}
finally {
    $source.Dispose()
}
