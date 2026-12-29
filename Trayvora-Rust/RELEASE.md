# Windows releases

## GitHub CI/CD

Windows CI now builds and tests only the Rust application. Every PR into main runs release-profile Rust tests, update tooling tests, packaging and installer smoke test under the existing required check. Pushes to main that change Rust or its workflow automatically publish the next patch release, unless the commit message contains `[skip release]`. Manual runs default to checks only; set **publish** to true on main to request publication. To choose a version explicitly, create a new lightweight `trayvora-rust-vX.Y.Z` tag on current main. A tag on an older revision is not published as Latest.

The read-only package job builds once, tests and smoke-tests the installer, then uploads the exact verified ZIP, installer, checksums and verification reports. A separate write-scoped job verifies identity and hashes before publishing only ZIP, installer and SHA256SUMS as a normal Latest release. It refuses to overwrite assets, republish an older tag, or publish after main advances. Re-running an already published version does not allocate another version. CI distribution is unsigned and does not configure the updater channel: the signed update process below remains separate.

C# Classic source and historical releases remain available, but no Classic build or publishing workflow runs.


Use PowerShell 7 and the build prerequisites from README.md. The packaging and update scripts never upload releases. They have two independent signing steps.

* Windows Authenticode uses a code signing certificate in the publisher's current-user certificate store and an RFC 3161 timestamp service. It signs both the application and the installer.
* Trayvora's updater verifies Ed25519 signatures over the native EXE metadata and SHA-256. Its public trust policy is installed beside the EXE. The publisher retains the private key separately.

## Prepare the public update policy

Provision an Ed25519 signing key in a protected location outside the checkout. Export its **public** key in SPKI PEM format. For a direct channel choose a permanent HTTPS manifest URL on a host that serves both the manifest and versioned EXEs directly with HTTP 200. Redirects, URL credentials, fragments, queries and cross-origin downloads are rejected. Replace the reserved example URLs and paths below.

```powershell
$public = 'E:\release-keys\trayvora-public.pem'
$policy = '.runtime\update-channel.json'
New-Item -ItemType Directory -Force -Path .runtime | Out-Null
node.exe scripts/update-channel.mjs init $public https://updates.example.test/rust/manifest.json $policy
```

Alternatively, opt in to **public GitHub Releases**. Use a repository you control, with a persistent release tagged `trayvora-rust-channel` that allows replacing its manifest asset. A separate release for each `trayvora-rust-vX.Y.Z` tag holds its own application EXE. The channel never follows `latest`, which may refer to the Classic installer. Use the canonical owner and repository names.

```powershell
$public = 'E:\release-keys\trayvora-public.pem'
$policy = '.runtime\update-channel.json'
New-Item -ItemType Directory -Force -Path .runtime | Out-Null
node.exe scripts/update-channel.mjs init-github $public bitcodepro/Trayvora $policy
```

The extra `githubRepository` field pins both URLs. The downloader accepts [GitHub's public asset response](https://docs.github.com/en/rest/releases/assets#get-a-release-asset) directly or one HTTP 302 to the [GitHub release asset host](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#communication-requirements-for-github-hosted-runners) under the release asset path. The temporary query stays in memory. No GitHub token, cookie or user credentials are required. Repositories whose releases require authentication need a separate public distribution repository or a direct channel. The same signature, version, size, digest and native EXE checks run on both transports.

Do this once per channel. Reuse the same public policy for future releases. Existing portable users can put the trusted public `update-channel.json` beside `Trayvora.exe`. A deployment without this file keeps updates disabled. Changing the trust key or host requires redistributing the policy through a trusted installer or equivalent controlled deployment. Never fetch a replacement policy from the update feed.

## Package

The development version in `src-tauri/Cargo.toml` must match `src-tauri/tauri.conf.json`. The tag build overlays the release version on both the compiled app and the installer. Each release must be newer than the installed version.

```powershell
$thumbprint = $env:TRAYVORA_SIGNING_THUMBPRINT
$tsa = $env:TRAYVORA_TIMESTAMP_URL
.\scripts\release.ps1 -Tag trayvora-rust-v1.2.3 -CertificateThumbprint $thumbprint -TimestampUrl $tsa -ChannelPath $policy
```

Signed builds also require 7-Zip in its default Program Files location to check the embedded application's publisher and timestamp. Tauri changes its bundle marker before packing. The report tracks the standalone EXE (`applicationSha256`) separately from the NSIS payload (`installedApplicationSha256`), which the installation smoke test checks. For unsigned builds the expected payload is derived from the standalone file by changing exactly the bundle tag.

Pass a 40-character certificate thumbprint and the timestamp server supplied by the certificate issuer. Missing, invalid or mismatched signatures and missing timestamps fail a signed build. Avoid placing private keys or passwords in the repository, CLI arguments or package. Provide only the public channel file to the packager.

The specified public policy goes into both the portable zip and installer. Omit both certificate options for an unsigned local build. Omit `-ChannelPath` to keep the channel disabled. For just the installer run `.\scripts\package.ps1` with the same options except `-Tag`. Its additional options support faster local iterations. Use `-UseExistingDependencies` only with already installed locked npm dependencies. Use `-SkipTests` only after the same revision has passed the Rust and publisher tests. `-TargetDirectory .runtime\release-x64` selects a separate build folder. By default the output is under `.runtime\package-target\release\bundle\nsis`.

On a **disposable** Windows profile check the report, run the installer smoke and inspect its updated report. This installs and uninstalls the application.

```powershell
$report = '.runtime\package-target\release\bundle\nsis\package-verification.json'
.\scripts\test-installer.ps1 -ReportPath $report
```

## Sign the portable update

On the publisher's signing machine use the final, already Authenticode-signed application EXE from the package report. Do not use the NSIS installer. The Ed25519 private key input is PKCS#8 PEM. Only the key file path is passed through the process environment. Supply the private file via the release secret manager, keep its ACL restricted, and revoke access after signing.

```powershell
$r = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
if (!$r.installerExecuted -or !$r.signerThumbprint -or $r.signatureStatus -ne 'Valid' -or
    $r.applicationSignatureStatus -ne 'Valid' -or (Get-FileHash $r.application).Hash -ne $r.applicationSha256 -or
    (Get-FileHash $policy).Hash -ne $r.channelSha256) { throw 'Verify the signed package and public channel first.' }
$channel = Get-Content -LiteralPath $policy -Raw | ConvertFrom-Json
$asset = if ($channel.githubRepository) {
    "https://github.com/$($channel.githubRepository)/releases/download/trayvora-rust-v$($r.version)/Trayvora-Rust.exe"
} else {
    "https://updates.example.test/rust/Trayvora-$($r.version).exe"
}
$output = ".runtime\manifest-$($r.version).json"
$env:TRAYVORA_UPDATE_KEY_FILE = 'E:\release-keys\trayvora-private.pem'
try {
    node.exe scripts/update-channel.mjs sign $policy $r.application $asset $output
    if ($LASTEXITCODE) { throw 'Signing failed.' }
} finally { Remove-Item Env:\TRAYVORA_UPDATE_KEY_FILE }
node.exe scripts/update-channel.mjs verify $policy $r.application $output
if ($LASTEXITCODE) { throw 'Verification failed.' }
```

The signer reads the application version from the native Windows file metadata, checks the x64 PE header and validates the signature against the pinned key before writing. The update manifest and policy creation commands refuse to overwrite earlier releases. An update replaces only the native executable. Use an installer for Whisper runtime, model, trust policy or resource changes.

For GitHub Releases, upload the exact `Trayvora-Rust.exe` from `$r.application` under the version tag. After verifying that download, upload `$output` as `manifest.json` under the channel tag. Keep old version assets available. No CI job publishes a channel. Pull requests run an unsigned release-profile build, tests and installation smoke test on a disposable GitHub-hosted Windows runner with read-only repository permissions and no publisher secrets.

For either host publish the exact signed EXE first. Retrieve its bytes and run `verify` against the downloaded file before publishing the JSON at the configured manifest URL. Test a real upgrade from the previous version on a disposable machine and check startup, rollback and the selected data directory. Keep the private key, local report and signing scripts off the web server.

## Local verification

`node.exe --test scripts/test-update-channel.mjs` uses temporary in-memory keys and synthetic PE bytes. Rust tests in `src-tauri/src/portable_update.rs` and `update_apply.rs` cover validation, replacement and rollback. A production signature and a live channel require the publisher's credentials and HTTPS host.
