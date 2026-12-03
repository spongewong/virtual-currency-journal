$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)

try {
    $path = $env:DIARY_OCR_IMAGE
    if (!$path) { exit 4 }
    if ((Get-Item -LiteralPath $path).Length -gt 30MB) { exit 5 }
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime]
    $null = [Windows.Storage.Streams.IRandomAccessStream,Windows.Storage.Streams,ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.SoftwareBitmap,Windows.Graphics.Imaging,ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapTransform,Windows.Graphics.Imaging,ContentType=WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrEngine,Windows.Media.Ocr,ContentType=WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrResult,Windows.Media.Ocr,ContentType=WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and $_.GetParameters().Length -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    } | Select-Object -First 1
    function Await-OcrOperation($operation, [Type]$type) {
        $task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
        $task.GetAwaiter().GetResult()
    }
    $languages = @([Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages)
    if (!$languages.Count) { exit 3 }
    $primary = $languages | Where-Object { $_.LanguageTag -like 'zh-*' } | Select-Object -First 1
    $engine = if ($primary) {
        [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($primary)
    } else {
        [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    }
    if (!$engine) { $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($languages[0]) }
    if (!$engine) { exit 3 }
    $file = Await-OcrOperation ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
    $stream = Await-OcrOperation ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    try {
        $decoder = Await-OcrOperation ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $limit = [Windows.Media.Ocr.OcrEngine]::MaxImageDimension
        $scale = [Math]::Min(1.0, $limit / [Math]::Max($decoder.OrientedPixelWidth, $decoder.OrientedPixelHeight))
        $transform = [Windows.Graphics.Imaging.BitmapTransform]::new()
        $transform.ScaledWidth = [Math]::Max(1, [Math]::Floor($decoder.OrientedPixelWidth * $scale))
        $transform.ScaledHeight = [Math]::Max(1, [Math]::Floor($decoder.OrientedPixelHeight * $scale))
        $operation = $decoder.GetSoftwareBitmapAsync([Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,
            [Windows.Graphics.Imaging.BitmapAlphaMode]::Ignore, $transform,
            [Windows.Graphics.Imaging.ExifOrientationMode]::RespectExifOrientation,
            [Windows.Graphics.Imaging.ColorManagementMode]::DoNotColorManage)
        $bitmap = Await-OcrOperation $operation ([Windows.Graphics.Imaging.SoftwareBitmap])
        try {
            $result = Await-OcrOperation ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
            if (!$result.Lines.Count) { exit 6 }
            [Console]::WriteLine(($result.Lines | ForEach-Object { $_.Text }) -join "`n")
            $lineNumber = 0
            $words = foreach ($line in $result.Lines) {
                foreach ($word in $line.Words) {
                    $rect = $word.BoundingRect
                    [pscustomobject]@{ Text = $word.Text; X = $rect.X; Right = $rect.X + $rect.Width;
                        Y = $rect.Y + $rect.Height / 2; Height = $rect.Height; Line = $lineNumber }
                }
                $lineNumber++
            }
            $table = [System.Collections.Generic.List[string]]::new()
            $row = [System.Collections.Generic.List[object]]::new()
            function Format-OcrRow($items) {
                $previous = $null
                $pieces = foreach ($item in ($items | Sort-Object X)) {
                    if ($null -ne $previous) {
                        $margin = if ($item.Line -eq $previous.Line) { 1.5 } else { 0.38 }
                        if ($item.X - $previous.Right -gt [Math]::Max($item.Height, $previous.Height) * $margin) { "`t" }
                        else { ' ' }
                    }
                    $item.Text
                    $previous = $item
                }
                $pieces -join ''
            }
            foreach ($word in ($words | Sort-Object Y)) {
                if ($row.Count -and $word.Y - $row[0].Y -gt [Math]::Max($word.Height, $row[0].Height) * 0.50) {
                    $table.Add((Format-OcrRow $row))
                    $row.Clear()
                }
                $row.Add($word)
            }
            if ($row.Count) { $table.Add((Format-OcrRow $row)) }
            [Console]::WriteLine('===OCR TABLE===')
            [Console]::Write($table -join "`n")
        } finally { $bitmap.Dispose() }
    } finally { $stream.Dispose() }
} catch {
    exit 4
}
