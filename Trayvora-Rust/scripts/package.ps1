param([switch]$Debug, [string[]]$ExtraConfig = @())
$ErrorActionPreference = 'Stop'
$project = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
if ((Split-Path -Leaf $project) -ne 'Trayvora-Rust') { throw 'Run this script from the Trayvora-Rust project.' }
Push-Location -LiteralPath $project
try {
    $runtime = Join-Path $project '.runtime'
    $env:CARGO_HOME = Join-Path $runtime 'cargo'
    $env:CARGO_TARGET_DIR = Join-Path $runtime 'package-target'
    $env:CARGO_BUILD_JOBS = '3'
    $env:npm_config_cache = Join-Path $runtime 'npm-cache'
    $env:npm_config_update_notifier = 'false'
    $env:TEMP = Join-Path $runtime 'tmp'
    $env:TMP = $env:TEMP
    $env:TAURI_BUNDLER_TOOLS_DIR = Join-Path $runtime 'bundler-tools'
    New-Item -ItemType Directory -Force -Path $env:CARGO_HOME,$env:TEMP,$env:TAURI_BUNDLER_TOOLS_DIR | Out-Null
    $config = Join-Path $project 'src-tauri/tauri.release.conf.json'
    $release = Get-Content -LiteralPath $config -Raw | ConvertFrom-Json
    if ($release.identifier -ne 'dev.trayvora.rust.preview' -or $release.productName -ne 'Trayvora Rust' -or $release.mainBinaryName -ne 'Trayvora-Rust') {
        throw 'Unexpected installer identity.'
    }
    npm.cmd ci --no-fund
    if ($LASTEXITCODE -ne 0) { throw 'npm dependency installation failed.' }
    & (Join-Path $PSScriptRoot 'prepare-whisper.ps1') -Project $project
    $resources = & (Join-Path $PSScriptRoot 'verify-resources.ps1') -Project $project
    if (!$resources.verified) { throw 'Whisper bundle verification failed.' }
    $buildArgs = @('build','--ci','--no-sign','--bundles','nsis','--config',$config)
    foreach ($overlay in $ExtraConfig) { $buildArgs += @('--config', $overlay) }
    $profile = 'release'
    if ($Debug) { $buildArgs += '--debug'; $profile = 'debug' }
    & ./node_modules/.bin/tauri.cmd @buildArgs
    if ($LASTEXITCODE -ne 0) { throw 'Tauri installer build failed.' }
    $bundles = Join-Path $env:CARGO_TARGET_DIR "$profile/bundle/nsis"
    $installers = @(Get-ChildItem -LiteralPath $bundles -Filter 'Trayvora Rust*_x64-setup.exe' -File)
    if ($installers.Count -ne 1) { throw 'Expected exactly one Trayvora Rust x64 installer.' }
    $exe = Join-Path $env:CARGO_TARGET_DIR "$profile/Trayvora-Rust.exe"
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Packaged application executable is missing.' }
    $report = [ordered]@{
        product = $release.productName
        identifier = $release.identifier
        application = $exe
        installer = $installers[0].FullName
        sha256 = (Get-FileHash -LiteralPath $installers[0].FullName -Algorithm SHA256).Hash
        bytes = $installers[0].Length
        signatureStatus = [string](Get-AuthenticodeSignature -LiteralPath $installers[0].FullName).Status
        resources = $resources.resources
        installMode = 'currentUser'
        installerExecuted = $false
    }
    $report | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $bundles 'package-verification.json') -Encoding utf8
    $report | ConvertTo-Json
}
finally { Pop-Location }
