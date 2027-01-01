# SVGからWindows用のICOを作る。図柄を変えたときだけ、リポジトリの最上位のフォルダーで実行する
# SVGはMicrosoft Edgeで描く
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $edge) { throw 'Microsoft Edge not found' }
$work = Join-Path ([IO.Path]::GetTempPath()) "osakarukan-icons-$PID"
New-Item -ItemType Directory $work | Out-Null

function New-Icon {
    param([string]$Name, [int[]]$Sizes, [string]$Small = $Name)
    # 大きさごとに描いた画像を、横に並べて1枚にする
    $x = 0; $body = ''
    foreach ($size in $Sizes) {
        $source = if ($size -le 24) { $Small } else { $Name }
        $svg = [IO.File]::ReadAllText("$PSScriptRoot\$source.svg").Replace('width="1024" height="1024"', "width=`"$size`" height=`"$size`" style=`"position:absolute;top:0;left:${x}px`"").Replace('"box"', "`"box$size`"").Replace('#box', "#box$size")
        $body += $svg; $x += $size
    }
    [IO.File]::WriteAllText("$work\$Name.html", "<!DOCTYPE html><meta charset=`"utf-8`"><body>$body")
    $options = '--headless=new', "--user-data-dir=`"$work\profile`"", '--force-device-scale-factor=1', '--hide-scrollbars', '--default-background-color=00000000', "--window-size=$([Math]::Max($x, 800)),600", "--screenshot=`"$work\$Name.png`"", "`"file:///$($work.Replace('\', '/'))/$Name.html`""
    Start-Process $edge $options -Wait
    $sheet = New-Object Drawing.Bitmap "$work\$Name.png"
    $images = @(); $x = 0
    foreach ($size in $Sizes) {
        $image = $sheet.Clone((New-Object Drawing.Rectangle $x, 0, $size, $size), [Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $stream = New-Object IO.MemoryStream
        if ($size -ge 256) {
            $image.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
        } else {
            # 下の行から並べた32ビットの画像と、透明な所を示す1ビットの画像
            $writer = New-Object IO.BinaryWriter $stream
            $writer.Write([int]40); $writer.Write([int]$size); $writer.Write([int](2 * $size)); $writer.Write([int16]1); $writer.Write([int16]32)
            foreach ($zero in 1..6) { $writer.Write([int]0) }
            $mask = New-Object byte[] ($size * 4 * [Math]::Ceiling($size / 32))
            $stride = $mask.Length / $size
            foreach ($row in 0..($size - 1)) {
                foreach ($column in 0..($size - 1)) {
                    $pixel = $image.GetPixel($column, $size - 1 - $row)
                    $writer.Write($pixel.ToArgb())
                    if ($pixel.A -eq 0) { $mask[$row * $stride + [Math]::Floor($column / 8)] += 128 -shr ($column % 8) }
                }
            }
            $writer.Write($mask)
        }
        $images += , $stream.ToArray(); $image.Dispose(); $x += $size
    }
    $sheet.Dispose()
    $file = New-Object IO.BinaryWriter ([IO.File]::Create("$PSScriptRoot\$Name.ico"))
    $file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]$Sizes.Count)
    $offset = 6 + 16 * $Sizes.Count
    foreach ($i in 0..($Sizes.Count - 1)) {
        $side = [byte]($Sizes[$i] % 256)
        $file.Write($side); $file.Write($side); $file.Write([int16]0); $file.Write([int16]1); $file.Write([int16]32)
        $file.Write([int]$images[$i].Length); $file.Write([int]$offset); $offset += $images[$i].Length
    }
    $images | ForEach-Object { $file.Write([byte[]]$_) }
    $file.Close()
}

New-Icon app 16, 20, 24, 32, 40, 48, 64, 256 -Small app-small
New-Icon input 16, 20, 24, 32, 40, 48
Remove-Item -LiteralPath $work -Recurse -Force
