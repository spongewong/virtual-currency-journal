$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$captureFile = $null

try {
    $path = $env:DIARY_OCR_IMAGE
    if ($env:DIARY_OCR_SCREEN -eq '1') {
        try {
            Add-Type -AssemblyName System.Windows.Forms
            Add-Type -Namespace VirtualDiary -Name ClipboardSequence -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern uint GetClipboardSequenceNumber();
'@
            $originalSequence = [VirtualDiary.ClipboardSequence]::GetClipboardSequenceNumber()
            Start-Process 'ms-screenclip:'
        } catch { exit 8 }
        $waiting = [Diagnostics.Stopwatch]::StartNew()
        while ($waiting.Elapsed.TotalSeconds -lt 45) {
            Start-Sleep -Milliseconds 200
            if ([VirtualDiary.ClipboardSequence]::GetClipboardSequenceNumber() -eq $originalSequence) { continue }
            try { $shot = [Windows.Forms.Clipboard]::GetImage() }
            catch [Runtime.InteropServices.ExternalException] { continue }
            if (!$shot) { continue }
            $captureFile = Join-Path ([IO.Path]::GetTempPath()) ("diary-snip-" + [guid]::NewGuid().ToString("N") + ".png")
            try { $shot.Save($captureFile, [Drawing.Imaging.ImageFormat]::Png) }
            finally { $shot.Dispose() }
            $path = $captureFile
            break
        }
        if (!$captureFile) { exit 7 }
    }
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
        function Read-OcrAtScale([double]$zoom) {
            $transform = [Windows.Graphics.Imaging.BitmapTransform]::new()
            $transform.ScaledWidth = [Math]::Max(1, [Math]::Round($decoder.OrientedPixelWidth * $zoom))
            $transform.ScaledHeight = [Math]::Max(1, [Math]::Round($decoder.OrientedPixelHeight * $zoom))
            $operation = $decoder.GetSoftwareBitmapAsync([Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,
                [Windows.Graphics.Imaging.BitmapAlphaMode]::Ignore, $transform,
                [Windows.Graphics.Imaging.ExifOrientationMode]::RespectExifOrientation,
                [Windows.Graphics.Imaging.ColorManagementMode]::DoNotColorManage)
            $bitmap = Await-OcrOperation $operation ([Windows.Graphics.Imaging.SoftwareBitmap])
            try {
                Await-OcrOperation ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
            } finally { $bitmap.Dispose() }
        }
        function Format-OcrTable($result) {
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
            $table -join "`n"
        }
        $result = Read-OcrAtScale $scale
        if (!$result.Lines.Count) { exit 6 }
        $detail = ($result.Lines | ForEach-Object { $_.Text }) -join "`n"
        $table = Format-OcrTable $result
        [Console]::Write($detail + "`n===OCR TABLE===`n" + $table)
        $compact = $table -replace '\s'
        $frequency = [regex]::Matches($compact, '\u6210\u4ea4\u5747\u4ef7|\u6210\u4ea4\u5747\u50f9').Count
        $orderDetail = $compact -match '\u8ba2\u5355\u8be6\u60c5'
        if ($frequency -gt 1 -or $orderDetail) {
            $fallback = Read-OcrAtScale ($scale * 0.80)
            if ($fallback.Lines.Count) {
                [Console]::Write("`n===OCR CARD ALT===`n" + (Format-OcrTable $fallback))
            }
        }
    } finally { $stream.Dispose() }
} catch {
    exit 4
} finally {
    if ($captureFile -and (Test-Path -LiteralPath $captureFile)) {
        Remove-Item -LiteralPath $captureFile -ErrorAction SilentlyContinue
    }
}
