# Windows releases

Use PowerShell 7 and the build prerequisites from README.md. The packaging and update scripts never upload releases. They have two independent signing steps.

* Windows Authenticode uses a code signing certificate in the publisher's current-user certificate store and an RFC 3161 timestamp service. It signs both the application and the installer.
* Trayvora's updater verifies Ed25519 signatures over the native EXE metadata and SHA-256. Its public trust policy is installed beside the EXE. The publisher retains the private key separately.

## Prepare the public update policy

Provision an Ed25519 signing key in a protected location outside the checkout. Export its **public** key in SPKI PEM format. Choose a permanent HTTPS manifest URL on a host that serves both the manifest and versioned EXEs directly with HTTP 200. Redirects, URL credentials, fragments, queries and cross-origin downloads are rejected. Replace the reserved example URLs and paths below.

```powershell
$public = 'E:\release-keys\trayvora-public.pem'
$policy = '.runtime\update-channel.json'
New-Item -ItemType Directory -Force -Path .runtime | Out-Null
node.exe scripts/update-channel.mjs init $public https://updates.example.test/rust/manifest.json $policy
```

Do this once per channel. Reuse the same public policy for future releases. Existing portable users can put the trusted public `update-channel.json` beside `Trayvora.exe`. A deployment without this file keeps updates disabled. Changing the trust key or host requires redistributing the policy through a trusted installer or equivalent controlled deployment. Never fetch a replacement policy from the update feed.

## Package

Set the same stable three-component version in `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`. Update the lock file before running the locked build. The app checks its compiled Cargo version at launch. Each release must be newer than the installed version.

```powershell
$thumbprint = $env:TRAYVORA_SIGNING_THUMBPRINT
$tsa = $env:TRAYVORA_TIMESTAMP_URL
.\scripts\package.ps1 -CertificateThumbprint $thumbprint -TimestampUrl $tsa -ChannelPath $policy
```

Signed builds also require 7-Zip in its default Program Files location to check the embedded application's publisher and timestamp. Tauri changes its bundle marker before packing. The report tracks the standalone EXE (`applicationSha256`) separately from the NSIS payload (`installedApplicationSha256`), which the installation smoke test checks. For unsigned builds the expected payload is derived from the standalone file by changing exactly the bundle tag.

Pass a 40-character certificate thumbprint and the timestamp server supplied by the certificate issuer. Missing, invalid or mismatched signatures and missing timestamps fail a signed build. Avoid placing private keys or passwords in the repository, CLI arguments or package. Provide only the public channel file to the packager.

Omit both certificate options for an unsigned local build. Omit `-ChannelPath` for an installer without updates. Use `-UseExistingDependencies` only with already installed locked npm dependencies. Use `-SkipTests` only after the same revision has passed the Rust and publisher tests. `-TargetDirectory .runtime\release-x64` selects a separate build folder. By default the output is under `.runtime\package-target\release\bundle\nsis`.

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
$asset = "https://updates.example.test/rust/Trayvora-$($r.version).exe"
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

Publish the exact signed EXE first. Retrieve its bytes and run `verify` against the downloaded file before publishing the JSON at the configured manifest URL. Test a real upgrade from the previous version on a disposable machine and check startup, rollback and the selected data directory. Keep the private key, local report and signing scripts off the web server.

## Local verification

`node.exe --test scripts/test-update-channel.mjs` uses temporary in-memory keys and synthetic PE bytes. Rust tests in `src-tauri/src/portable_update.rs` and `update_apply.rs` cover validation, replacement and rollback. A production signature and a live channel require the publisher's credentials and HTTPS host.
