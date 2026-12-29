param(
    [switch]$Debug,
    [switch]$UseExistingDependencies,
    [string]$TargetDirectory = '.runtime/package-target',
    [switch]$SkipTests,
    [string]$CertificateThumbprint,
    [uri]$TimestampUrl,
    [string]$ChannelPath,
    [string[]]$ExtraConfig = @()
)
$ErrorActionPreference = 'Stop'
$project = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
if ((Split-Path -Leaf $project) -ne 'Trayvora-Rust') { throw 'Run this script from the Trayvora-Rust project.' }
$signing = $PSBoundParameters.ContainsKey('CertificateThumbprint') -or $PSBoundParameters.ContainsKey('TimestampUrl')
if ($signing) {
    if ($Debug) { throw 'Only release builds can be signed.' }
    if ($CertificateThumbprint -notmatch '^[0-9A-Fa-f]{40}$' -or
        !$TimestampUrl.IsAbsoluteUri -or $TimestampUrl.Scheme -notin @('http','https') -or $TimestampUrl.UserInfo) {
        throw 'Signing requires a certificate thumbprint and an RFC 3161 timestamp URL.'
    }
    $certificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
    $now = Get-Date
    if (!$certificate.HasPrivateKey -or $certificate.NotAfter -le $now -or $certificate.NotBefore -gt $now -or
        '1.3.6.1.5.5.7.3.3' -notin $certificate.EnhancedKeyUsageList.ObjectId) {
        throw 'Choose a valid code signing certificate with a private key in CurrentUser/My.'
    }
}
if ($PSBoundParameters.ContainsKey('ChannelPath')) {
    if ($Debug -or [string]::IsNullOrWhiteSpace($ChannelPath)) { throw 'Specify a public channel file for a release build.' }
    $ChannelPath = (Resolve-Path -LiteralPath $ChannelPath).ProviderPath
}
$previousVersion = $env:TRAYVORA_VERSION
Push-Location -LiteralPath $project
try {
    $runtime = Join-Path $project '.runtime'
    $env:CARGO_HOME = Join-Path $runtime 'cargo'
    $env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($TargetDirectory, $project)
    if (!$env:CARGO_TARGET_DIR.StartsWith($runtime + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Choose a Cargo target below the project .runtime folder.'
    }
    $env:CARGO_BUILD_JOBS = '3'
    $env:npm_config_cache = Join-Path $runtime 'npm-cache'
    $env:npm_config_update_notifier = 'false'
    $env:TEMP = Join-Path $runtime 'tmp'
    $env:TMP = $env:TEMP
    $env:TAURI_BUNDLER_TOOLS_DIR = Join-Path $runtime 'bundler-tools'
    New-Item -ItemType Directory -Force -Path $env:CARGO_HOME,$env:TEMP,$env:TAURI_BUNDLER_TOOLS_DIR,$env:CARGO_TARGET_DIR | Out-Null
    $config = Join-Path $project 'src-tauri/tauri.release.conf.json'
    $release = Get-Content -LiteralPath $config -Raw | ConvertFrom-Json -AsHashtable
    if ($release.identifier -ne 'dev.trayvora.rust.preview' -or $release.productName -ne 'Trayvora Rust' -or $release.mainBinaryName -ne 'Trayvora-Rust') {
        throw 'Unexpected installer identity.'
    }
    $version = (Get-Content -LiteralPath './src-tauri/tauri.conf.json' -Raw | ConvertFrom-Json).version
    $crate = Get-Content -LiteralPath './src-tauri/Cargo.toml' -Raw
    if ($crate -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$' -or $Matches[1] -ne $version) {
        throw 'Set matching stable versions in Cargo.toml and tauri.conf.json before packaging.'
    }
    # A release tag can change the version but never override signing, identity or resources.
    if ($ExtraConfig.Count -gt 1) { throw 'Only one release version overlay is supported.' }
    if ($ExtraConfig.Count) {
        $overlay = Get-Content -LiteralPath $ExtraConfig[0] -Raw | ConvertFrom-Json -AsHashtable
        if ($overlay.Count -ne 1 -or $overlay.version -isnot [string] -or
            $overlay.version -notmatch '\A(0|[1-9][0-9]{0,8})(\.(0|[1-9][0-9]{0,8})){2}\z') {
            throw 'The release overlay must contain only a stable version.'
        }
        $version = $overlay.version
        $release.version = $version
    }
    $env:TRAYVORA_VERSION = $version
    if ($signing) {
        $release.bundle.windows.certificateThumbprint = $CertificateThumbprint
        $release.bundle.windows.digestAlgorithm = 'sha256'
        $release.bundle.windows.timestampUrl = $TimestampUrl.AbsoluteUri
        $release.bundle.windows.tsp = $true
    }
    $channelHash = $null
    if ($ChannelPath) {
        $staged = Join-Path $env:CARGO_TARGET_DIR 'update-channel.json'
        # Validate and copy only the public policy, never a manifest or key file.
        & node.exe ./scripts/update-channel.mjs check-policy $ChannelPath $staged
        if ($LASTEXITCODE) { throw 'Update policy validation failed.' }
        $channelHash = (Get-FileHash -LiteralPath $staged).Hash
        $release.bundle.resources[$staged] = 'update-channel.json'
    }
    if ($signing -or $ChannelPath -or $ExtraConfig.Count) {
        $config = Join-Path $env:CARGO_TARGET_DIR 'tauri.package.conf.json'
        $release | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $config -Encoding utf8
    }
    if ($UseExistingDependencies) {
        if (!(Test-Path -LiteralPath './node_modules/.bin/tauri.cmd' -PathType Leaf)) {
            throw 'Run npm ci before choosing -UseExistingDependencies.'
        }
    } else {
        npm.cmd ci --no-fund
        if ($LASTEXITCODE -ne 0) { throw 'npm dependency installation failed.' }
    }
    & (Join-Path $PSScriptRoot 'prepare-whisper.ps1') -Project $project
    $resources = & (Join-Path $PSScriptRoot 'verify-resources.ps1') -Project $project
    if (!$resources.verified) { throw 'Whisper bundle verification failed.' }
    $buildArgs = @('build','--ci','--bundles','nsis','--config',$config)
    if (!$signing) { $buildArgs += '--no-sign' }
    $profile = 'release'
    if ($Debug) { $buildArgs += '--debug'; $profile = 'debug' }
    if (!$SkipTests) {
        # cargo test with custom-protocol embeds dist. Build it before the clean-checkout test.
        npm.cmd run build
        if ($LASTEXITCODE) { throw 'React build failed.' }
        $testArgs = @('test','--locked','--manifest-path','src-tauri/Cargo.toml','--features','custom-protocol')
        if (!$Debug) { $testArgs += '--release' }
        & cargo @testArgs
        if ($LASTEXITCODE) { throw 'Rust tests failed.' }
        & node.exe --test ./scripts/test-update-channel.mjs
        if ($LASTEXITCODE) { throw 'Update channel tests failed.' }
    }
    & ./node_modules/.bin/tauri.cmd @buildArgs
    if ($LASTEXITCODE -ne 0) { throw 'Tauri installer build failed.' }
    $bundles = Join-Path $env:CARGO_TARGET_DIR "$profile/bundle/nsis"
    $installer = Get-Item -LiteralPath (Join-Path $bundles "Trayvora Rust_${version}_x64-setup.exe")
    $exe = Join-Path $env:CARGO_TARGET_DIR "$profile/Trayvora-Rust.exe"
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Packaged application executable is missing.' }
    $appSignature = Get-AuthenticodeSignature -LiteralPath $exe
    $installerSignature = Get-AuthenticodeSignature -LiteralPath $installer.FullName
    if ($signing) {
        foreach ($signature in @($appSignature,$installerSignature)) {
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $CertificateThumbprint -or
                !$signature.TimeStamperCertificate) { throw 'Expected a valid timestamped signature from the requested publisher on both EXEs.' }
        }
    }
    $report = [ordered]@{
        product = $release.productName
        identifier = $release.identifier
        version = $version
        application = $exe
        applicationSha256 = (Get-FileHash -LiteralPath $exe).Hash
        installedApplicationSha256 = (& ./scripts/installed-hash.ps1 -Application $exe -Installer $installer.FullName -CertificateThumbprint $CertificateThumbprint)
        applicationSignatureStatus = [string]$appSignature.Status
        installer = $installer.FullName
        sha256 = (Get-FileHash -LiteralPath $installer.FullName).Hash
        bytes = $installer.Length
        signatureStatus = [string]$installerSignature.Status
        signerThumbprint = $CertificateThumbprint
        channelSha256 = $channelHash
        resources = $resources.resources
        installMode = 'currentUser'
        installerExecuted = $false
    }
    $report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $bundles 'package-verification.json') -Encoding utf8
    $report | ConvertTo-Json -Depth 6
}
finally {
    $env:TRAYVORA_VERSION = $previousVersion
    Pop-Location
}
