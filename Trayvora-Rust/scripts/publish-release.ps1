param(
    [Parameter(Mandatory)][string]$ArtifactRoot,
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Commit,
    [string]$Repository,
    [switch]$VerifyOnly
)
$ErrorActionPreference = 'Stop'
$pattern = '^trayvora-rust-v(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'
if ($Tag -notmatch $pattern -or $Commit -notmatch '^[0-9a-f]{40}$') { throw 'Invalid release identity.' }
$version = $Tag.Substring('trayvora-rust-v'.Length)
$zipName = "Trayvora-Rust-v$version-win-x64.zip"
$exeName = "Trayvora-Rust-$version-win-x64-setup.exe"
$assetNames = @($zipName, $exeName, 'SHA256SUMS')
$required = @($assetNames + 'verify-package.json' + 'package-verification.json')
$root = (Resolve-Path -LiteralPath $ArtifactRoot).ProviderPath
$files = @(Get-ChildItem -LiteralPath $root -Force)
if ($files.Count -ne $required.Count -or @($files | Where-Object { $_.PSIsContainer -or $_.Name -cnotin $required }).Count) {
    throw 'Unexpected release artifact contents.'
}
$hashes = @{}
foreach ($name in $assetNames) {
    $hashes[$name] = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $root $name)).Hash.ToLowerInvariant()
}
$sums = @(Get-Content -LiteralPath (Join-Path $root 'SHA256SUMS'))
$expectedSums = @("$($hashes[$zipName])  $zipName", "$($hashes[$exeName])  $exeName")
if ($sums.Count -ne 2 -or $sums[0] -cne $expectedSums[0] -or $sums[1] -cne $expectedSums[1]) {
    throw 'Release checksums mismatch.'
}
$portable = Get-Content -LiteralPath (Join-Path $root 'verify-package.json') -Raw | ConvertFrom-Json
$smoke = Get-Content -LiteralPath (Join-Path $root 'package-verification.json') -Raw | ConvertFrom-Json
if ($portable.success -ne $true -or $portable.version -cne $version -or
    $smoke.installerExecuted -ne $true -or $smoke.sha256 -ine $hashes[$exeName] -or
    !$smoke.applicationSha256 -or $smoke.applicationSha256 -notmatch '^[0-9a-fA-F]{64}$') {
    throw 'Missing or inconsistent package/installer verification.'
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead((Join-Path $root $zipName))
try {
    $folder = "Trayvora-Rust-v$version-win-x64"
    $meta = @($archive.Entries | Where-Object { $_.FullName.Replace('\','/') -ceq "$folder/VERSION.txt" })
    $binary = @($archive.Entries | Where-Object { $_.FullName.Replace('\','/') -ceq "$folder/Trayvora-Rust.exe" })
    if ($meta.Count -ne 1 -or $binary.Count -ne 1) { throw 'Portable package identity missing.' }
    $reader = [IO.StreamReader]::new($meta[0].Open())
    try { $lines = @($reader.ReadToEnd().TrimEnd("`r","`n") -split '\r?\n') } finally { $reader.Dispose() }
    if ($lines.Count -ne 3 -or $lines[0] -cne "Trayvora Rust $version" -or
        $lines[1] -cne "Tag: $Tag" -or $lines[2] -cne "Commit: $Commit") { throw 'Portable version/commit mismatch.' }
    $stream = $binary[0].Open()
    try { $appHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) } finally { $stream.Dispose() }
    if ($appHash -ine $smoke.applicationSha256) { throw 'Portable application differs from verified installer input.' }
} finally { $archive.Dispose() }
Write-Host "Verified $Tag at $Commit (ZIP, installer, checksums and smoke report)."
if ($VerifyOnly) { return }

# This job receives a write token only on trusted main/tag events, never on PRs.
if ($Repository -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or
    !$env:GITHUB_ACTIONS -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:GITHUB_REPOSITORY -cne $Repository -or $env:GITHUB_SHA -cne $Commit -or
    $env:GITHUB_EVENT_NAME -notin @('push','workflow_dispatch') -or
    ($env:GITHUB_REF -cne 'refs/heads/main' -and $env:GITHUB_REF -cne "refs/tags/$Tag")) {
    throw 'Publishing requires a trusted main or matching tag workflow.'
}
function Invoke-Gh {
    param([Parameter(ValueFromRemainingArguments)][string[]]$Arguments)
    $result = & gh @Arguments
    if ($LASTEXITCODE -ne 0) { throw "GitHub CLI failed (exit $LASTEXITCODE)." }
    return $result
}
function Assert-CurrentMain {
    $main = Invoke-Gh api "repos/$Repository/git/ref/heads/main" --jq '.object.sha'
    if ($main -cne $Commit) { throw 'Main advanced; publish from the current main revision instead.' }
}
function Get-ReleaseTags {
    $tags = @(Invoke-Gh api "repos/$Repository/git/matching-refs/tags/trayvora-rust-v" --jq '.[] | {ref,sha:.object.sha,type:.object.type}' | ForEach-Object { $_ | ConvertFrom-Json })
    foreach ($item in $tags) {
        $name = $item.ref.Substring('refs/tags/'.Length)
        if ($name -match $pattern) {
            if ([version]$name.Substring('trayvora-rust-v'.Length) -gt [version]$version) {
                throw "Newer release tag exists ($name); refusing to publish an older version as Latest."
            }
            if ($name -ceq $Tag -and ($item.type -cne 'commit' -or $item.sha -cne $Commit)) { throw 'Existing release tag refers to a different revision or is not a lightweight commit tag.' }
        }
    }
    return $tags
}
function Find-Release {
    $matches = @(Invoke-Gh api "repos/$Repository/releases" --paginate --jq '.[] | {id,tag_name,draft,prerelease,assets:[.assets[]|{name,digest,state}]}' | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object tag_name -ceq $Tag)
    if ($matches.Count -gt 1) { throw 'Multiple releases have the same tag.' }
    return $matches
}
function Assert-Assets($Release) {
    foreach ($asset in $Release.assets) {
        if ($asset.name -cnotin $assetNames -or $asset.state -ne 'uploaded' -or $asset.digest -cne "sha256:$($hashes[$asset.name])") {
            throw "Unexpected or mismatched asset: $($asset.name). Refusing overwrite."
        }
    }
    if (@($Release.assets.name | Select-Object -Unique).Count -ne @($Release.assets).Count) { throw 'Duplicate release assets.' }
}
Assert-CurrentMain
$tags = @(Get-ReleaseTags)
$existing = @(Find-Release)
if ($existing.Count -eq 1 -and !$existing[0].draft) {
    if ($existing[0].prerelease -or !($tags.ref -ccontains "refs/tags/$Tag")) { throw 'Existing published release has unexpected state.' }
    # Successful reruns never overwrite or create another release, even if a rebuilt binary is not bit-reproducible.
    if (@($existing[0].assets).Count -ne 3 -or @($assetNames | Where-Object { $_ -cnotin $existing[0].assets.name }).Count) { throw 'Existing release assets are incomplete.' }
    Write-Host "$Tag is already published; unchanged."
    return
}
if (!($tags.ref -ccontains "refs/tags/$Tag")) {
    Invoke-Gh api --method POST "repos/$Repository/git/refs" -f "ref=refs/tags/$Tag" -f "sha=$Commit" --jq '.ref' | Out-Host
}
$null = Get-ReleaseTags
if (!$existing.Count) {
    $notes = @"
Windows x64 Rust/Tauri release. Portable ZIP and NSIS installer include bundled Whisper resources. Rust tests, package verification and installer smoke test passed.

Unsigned distribution; Rust auto-update channel is not configured. Live authenticated provider and hardware suspend/resume checks are not included in CI.

Source commit: $Commit
CI: $env:GITHUB_SERVER_URL/$Repository/actions/runs/$env:GITHUB_RUN_ID
"@
    Invoke-Gh release create $Tag --repo $Repository --verify-tag --draft --title "Trayvora Rust $version" --notes $notes | Out-Host
    $existing = @(Find-Release)
}
if ($existing.Count -ne 1 -or !$existing[0].draft -or $existing[0].prerelease) { throw 'Expected a normal draft release.' }
Assert-Assets $existing[0]
$missing = @($assetNames | Where-Object { $_ -cnotin $existing[0].assets.name } | ForEach-Object { Join-Path $root $_ })
if ($missing.Count) { Invoke-Gh release upload $Tag --repo $Repository @missing | Out-Host }
$release = @(Find-Release)
if ($release.Count -ne 1 -or !$release[0].draft -or @($release[0].assets).Count -ne 3) { throw 'Release upload incomplete.' }
Assert-Assets $release[0]
Assert-CurrentMain
$null = Get-ReleaseTags
Invoke-Gh api --method PATCH "repos/$Repository/releases/$($release[0].id)" -F draft=false -F prerelease=false -f make_latest=true --jq '.html_url' | Out-Host
$latest = Invoke-Gh api "repos/$Repository/releases/latest" --jq '.tag_name'
if ($latest -cne $Tag) { throw 'Latest verification failed.' }
Write-Host "Published $Tag as Latest."
