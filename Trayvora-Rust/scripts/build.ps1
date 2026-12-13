$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $project
try {
    $runtime = Join-Path $project '.runtime'
    $env:CARGO_HOME = Join-Path $runtime 'cargo'
    $env:CARGO_TARGET_DIR = Join-Path $runtime 'target'
    $env:npm_config_cache = Join-Path $runtime 'npm-cache'
    $env:npm_config_update_notifier = 'false'
    $env:TEMP = Join-Path $runtime 'tmp'
    $env:TMP = $env:TEMP
    New-Item -ItemType Directory -Force -Path $env:CARGO_HOME, $env:npm_config_cache, $env:TEMP | Out-Null

    npm.cmd ci --no-fund
    if ($LASTEXITCODE -ne 0) { throw 'npm dependency installation failed.' }
    npm.cmd run build
    if ($LASTEXITCODE -ne 0) { throw 'React build failed.' }
    cargo test --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol
    if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed.' }
    cargo build --locked --manifest-path src-tauri/Cargo.toml --features custom-protocol
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
    $exe = Join-Path $env:CARGO_TARGET_DIR 'debug/trayvora.exe'
    $portable = Join-Path $project 'Trayvora.exe'
    Copy-Item -LiteralPath $exe -Destination $portable -Force
    Write-Output $portable
}
finally {
    Pop-Location
}
