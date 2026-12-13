param([string]$Project = (Split-Path -Parent $PSScriptRoot))
$ErrorActionPreference = 'Stop'
$Project = (Resolve-Path -LiteralPath $Project).ProviderPath
$manifest = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'whisper-resources.json') -Raw | ConvertFrom-Json

function Test-Artifact([string]$Path, $Expected) {
    $item = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    return ($null -ne $item -and !$item.PSIsContainer -and
        !($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and $item.Length -eq $Expected.bytes -and
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -eq $Expected.sha256)
}

foreach ($name in @('.runtime', 'whisper', 'models')) {
    $directory = New-Item -ItemType Directory -Path (Join-Path $Project $name) -Force
    if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Use a regular resource directory: $name"
    }
}

$missing = @($manifest.files | Where-Object { !(Test-Artifact (Join-Path $Project $_.path) $_) })
if ($missing.Count -eq 0) { return }

$runtime = Join-Path $Project '.runtime'
$stage = Join-Path $runtime ('whisper-download-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $binaries = @($missing | Where-Object { $_.path.StartsWith('whisper/') })
    if ($binaries.Count) {
        $archivePath = Join-Path $stage 'runtime.zip'
        Invoke-WebRequest -Uri $manifest.runtime.url -OutFile $archivePath -TimeoutSec 180
        if (!(Test-Artifact $archivePath $manifest.runtime)) { throw 'Whisper runtime archive failed SHA-256 verification.' }
        $archive = [IO.Compression.ZipFile]::OpenRead($archivePath)
        try {
            foreach ($expected in $binaries) {
                $name = Split-Path -Leaf $expected.path
                $entries = @($archive.Entries | Where-Object Name -CEQ $name)
                if ($entries.Count -ne 1 -or $entries[0].Length -ne $expected.bytes) {
                    throw "Unexpected Whisper archive entry: $name"
                }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], (Join-Path $stage $name))
            }
        }
        finally { $archive.Dispose() }
    }
    foreach ($expected in $missing | Where-Object { $_.path.StartsWith('models/') }) {
        Invoke-WebRequest -Uri $manifest.modelUrl -OutFile (Join-Path $stage (Split-Path -Leaf $expected.path)) -TimeoutSec 300
    }
    foreach ($expected in $missing) {
        $file = Join-Path $stage (Split-Path -Leaf $expected.path)
        if (!(Test-Artifact $file $expected)) { throw "SHA-256 verification failed: $($expected.path)" }
    }
    foreach ($expected in $missing) {
        $file = Join-Path $stage (Split-Path -Leaf $expected.path)
        [IO.File]::Move($file, (Join-Path $Project $expected.path), $true)
    }
}
finally {
    $resolved = (Resolve-Path -LiteralPath $stage).ProviderPath
    if ($resolved -ieq $stage -and (Split-Path -Parent $resolved) -ieq $runtime) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
