param([string]$Project = (Split-Path -Parent $PSScriptRoot))
$ErrorActionPreference = 'Stop'
$Project = (Resolve-Path -LiteralPath $Project).Path
$required = @('whisper/whisper-cli.exe','whisper/whisper.dll','whisper/ggml.dll','whisper/ggml-base.dll','whisper/ggml-cpu.dll','models/ggml-base.bin')
$files = foreach ($relative in $required) {
    $file = Get-Item -LiteralPath (Join-Path $Project $relative)
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -eq 0) { throw "Invalid bundled resource: $relative" }
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    if ($relative -eq 'models/ggml-base.bin' -and ($file.Length -ne 147951465 -or $hash -ne '60ED5BC3DD14EEA856493D334349B405782DDCAF0028D4B5DF4088345FBA2EFE')) { throw 'Whisper Base model failed integrity verification.' }
    [ordered]@{ path = $relative; bytes = $file.Length; sha256 = $hash }
}
$config = Get-Content -LiteralPath (Join-Path $Project 'src-tauri/tauri.release.conf.json') -Raw | ConvertFrom-Json
if ($config.bundle.resources.'../whisper/' -ne 'whisper/' -or $config.bundle.resources.'../models/ggml-base.bin' -ne 'models/ggml-base.bin') { throw 'Installer must preserve beside-executable whisper/ and models/ paths.' }
[ordered]@{ verified = $true; resources = @($files) }
