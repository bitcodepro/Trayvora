param(
    [string]$Project = (Split-Path -Parent $PSScriptRoot),
    [string]$ResourceRoot = $Project
)
$ErrorActionPreference = 'Stop'
$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'whisper-resources.json') -Raw | ConvertFrom-Json
$config = Get-Content -LiteralPath (Join-Path $Project 'src-tauri/tauri.release.conf.json') -Raw | ConvertFrom-Json
$mappings = $config.bundle.resources.PSObject.Properties
if (@($mappings).Count -ne $manifest.files.Count) { throw 'Unexpected installer resource mapping.' }
$files = foreach ($expected in $manifest.files) {
    $relative = $expected.path
    if ($config.bundle.resources."../$relative" -ne $relative) {
        throw "Installer must preserve the beside-executable path: $relative"
    }
    $file = Get-Item -LiteralPath (Join-Path $ResourceRoot $relative)
    $parent = $file.Directory
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -ne $expected.bytes) {
        throw "Invalid bundled resource: $relative"
    }
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    if ($hash -ne $expected.sha256) { throw "SHA-256 verification failed: $relative" }
    [ordered]@{ path = $relative; bytes = $file.Length; sha256 = $hash }
}
[ordered]@{ verified = $true; resources = @($files) }
