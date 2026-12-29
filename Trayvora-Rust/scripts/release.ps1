param(
    # A release tag such as trayvora-rust-v1.2.3; GitHub Actions passes the pushed tag.
    [string]$Tag = $env:GITHUB_REF_NAME,
    [string]$CertificateThumbprint,
    [uri]$TimestampUrl,
    [string]$ChannelPath
)
# Builds the release artifacts for a trayvora-rust-vX.Y.Z tag without publishing anything:
# the NSIS installer, a portable zip with START.txt and VERSION.txt, and SHA256SUMS.
# The executable and installer are stamped with the tag's version.
$ErrorActionPreference = 'Stop'
$project = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
if ((Split-Path -Leaf $project) -ne 'Trayvora-Rust') { throw 'Run this script from the Trayvora-Rust project.' }
$part = '(0|[1-9][0-9]{0,8})'
if ($Tag -notmatch "^trayvora-rust-v$part\.$part\.$part$") {
    throw "Use a release tag like trayvora-rust-v1.2.3 (got '$Tag')."
}
$version = $Tag.Substring('trayvora-rust-v'.Length)
$runtime = Join-Path $project '.runtime'
$output = Join-Path $runtime "release/$version"
if (Test-Path -LiteralPath $output) { Remove-Item -LiteralPath $output -Recurse -Force }
New-Item -ItemType Directory -Force -Path $output | Out-Null

# The version reaches the Rust code through TRAYVORA_VERSION and the bundle through a config overlay.
$versionConfig = Join-Path $output 'tauri.version.json'
@{ version = $version } | ConvertTo-Json | Set-Content -LiteralPath $versionConfig -Encoding utf8
$options = @{}
foreach ($name in @('CertificateThumbprint', 'TimestampUrl', 'ChannelPath')) {
    if ($PSBoundParameters.ContainsKey($name)) { $options[$name] = $PSBoundParameters[$name] }
}
& (Join-Path $PSScriptRoot 'package.ps1') -ExtraConfig $versionConfig @options | Out-Host
if (!$?) { throw 'Installer build failed.' }

$target = Join-Path $runtime 'package-target/release'
$exe = Join-Path $target 'Trayvora-Rust.exe'
$bundles = Join-Path $target 'bundle/nsis'
$installers = @(Get-ChildItem -LiteralPath $bundles -Filter "Trayvora Rust_${version}_x64-setup.exe" -File)
if ($installers.Count -ne 1) { throw "Expected one installer stamped with version $version." }

$name = "Trayvora-Rust-v$version-win-x64"
$portable = Join-Path $output $name
New-Item -ItemType Directory -Path $portable | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $portable 'Trayvora-Rust.exe')
if ($ChannelPath) {
    $report = Get-Content -LiteralPath (Join-Path $bundles 'package-verification.json') -Raw | ConvertFrom-Json
    $policy = Join-Path $portable 'update-channel.json'
    Copy-Item -LiteralPath (Join-Path $runtime 'package-target/update-channel.json') -Destination $policy
    if ((Get-FileHash -LiteralPath $policy).Hash -ne $report.channelSha256) { throw 'Portable update channel mismatch.' }
}
$resources = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'whisper-resources.json') -Raw | ConvertFrom-Json
foreach ($file in $resources.files) {
    $destination = Join-Path $portable $file.path
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destination) | Out-Null
    Copy-Item -LiteralPath (Join-Path $project $file.path) -Destination $destination
}
& (Join-Path $PSScriptRoot 'verify-resources.ps1') -Project $project -ResourceRoot $portable | Out-Null
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'portable/START.txt') -Destination $portable
Copy-Item -LiteralPath (Join-Path $project 'README.md') -Destination $portable
Copy-Item -LiteralPath (Join-Path $project 'THIRD_PARTY_NOTICES.md') -Destination $portable
$commit = (git -C $project rev-parse HEAD 2>$null)
Set-Content -LiteralPath (Join-Path $portable 'VERSION.txt') -Encoding ascii -Value @(
    "Trayvora Rust $version", "Tag: $Tag", "Commit: $commit"
)

# The packaged executable checks its own version, data location and bundled files.
$report = Join-Path $output 'verify-package.json'
$previousData = $env:TRAYVORA_RUST_DATA_DIR
Remove-Item Env:TRAYVORA_RUST_DATA_DIR -ErrorAction SilentlyContinue
try {
    $probe = Start-Process -FilePath (Join-Path $portable 'Trayvora-Rust.exe') -ArgumentList @('--verify-package', "`"$report`"") -Wait -PassThru -WindowStyle Hidden
}
finally {
    if ($previousData) { $env:TRAYVORA_RUST_DATA_DIR = $previousData }
}
$result = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
if ($probe.ExitCode -ne 0 -or !$result.success -or $result.version -ne $version) {
    throw "Package self-check failed: $($result.error)"
}
if (Test-Path -LiteralPath (Join-Path $portable 'trayvora-data')) { throw 'The self-check must not create a data folder.' }

$zip = Join-Path $output "$name.zip"
Compress-Archive -Path $portable -DestinationPath $zip
$installer = Join-Path $output "Trayvora-Rust-$version-win-x64-setup.exe"
Copy-Item -LiteralPath $installers[0].FullName -Destination $installer
$sums = foreach ($file in @($zip, $installer)) {
    "$((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant())  $([IO.Path]::GetFileName($file))"
}
Set-Content -LiteralPath (Join-Path $output 'SHA256SUMS') -Value $sums -Encoding ascii
Remove-Item -LiteralPath $versionConfig
[ordered]@{
    version = $version
    zip = $zip
    installer = $installer
    sums = Join-Path $output 'SHA256SUMS'
    selfCheck = $report
} | ConvertTo-Json
