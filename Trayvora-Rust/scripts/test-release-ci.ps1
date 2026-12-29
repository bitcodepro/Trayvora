$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-ci-plan.ps1')
function Assert-Equal($actual, $expected, [string]$label) {
    if ($actual -cne $expected) { throw "$label : expected '$expected', got '$actual'." }
}
function Assert-Throws([scriptblock]$Body, [string]$Message) {
    try { & $Body | Out-Null } catch { if ($_.Exception.Message -notlike "*$Message*") { throw }; return }
    throw "Expected failure: $Message"
}
$tags = @('trayvora-rust-v0.1.9','trayvora-rust-v0.1.26','trayvora-rust-channel','trayvora-rust-v0.1.30-rc')
Assert-Equal (Get-RustReleaseTag pull_request refs/pull/1/merge $false '' $tags @()) $null 'PR never publishes'
Assert-Equal (Get-RustReleaseTag push refs/heads/main $false 'Feature' $tags @()) 'trayvora-rust-v0.1.27' 'Numeric next version'
Assert-Equal (Get-RustReleaseTag push refs/heads/main $false '[skip release] CI-only' $tags @()) $null 'Skip release'
Assert-Equal (Get-RustReleaseTag workflow_dispatch refs/heads/main $false '' $tags @()) $null 'Manual check'
Assert-Equal (Get-RustReleaseTag workflow_dispatch refs/heads/main $true '' $tags @('trayvora-rust-v0.1.26')) 'trayvora-rust-v0.1.26' 'Retry same commit'
Assert-Equal (Get-RustReleaseTag push refs/tags/trayvora-rust-v0.2.0 $false '' $tags @()) 'trayvora-rust-v0.2.0' 'Explicit tag'
Assert-Throws { Get-RustReleaseTag workflow_dispatch refs/heads/feature $true '' $tags @() } 'Publish only from main'
Assert-Throws { Get-RustReleaseTag push refs/tags/trayvora-rust-v0.02.0 $false '' $tags @() } 'Invalid release tag'
Assert-Throws { Get-RustReleaseTag push refs/heads/main $false 'Feature' @() @() } 'No prior Rust release tag'

$root = Join-Path ([IO.Path]::GetTempPath()) ('trayvora-release-ci-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $stage = Join-Path $root 'artifact'
    $folder = Join-Path $root 'Trayvora-Rust-v0.1.27-win-x64'
    New-Item -ItemType Directory -Path $stage,$folder | Out-Null
    $commit = '0123456789abcdef0123456789abcdef01234567'
    $tag = 'trayvora-rust-v0.1.27'
    Set-Content -LiteralPath (Join-Path $folder 'VERSION.txt') -Value @('Trayvora Rust 0.1.27',"Tag: $tag","Commit: $commit") -Encoding ascii
    Set-Content -LiteralPath (Join-Path $folder 'Trayvora-Rust.exe') -Value 'synthetic native binary' -Encoding ascii
    $zip = Join-Path $stage 'Trayvora-Rust-v0.1.27-win-x64.zip'
    $exe = Join-Path $stage 'Trayvora-Rust-0.1.27-win-x64-setup.exe'
    Compress-Archive -LiteralPath $folder -DestinationPath $zip
    Set-Content -LiteralPath $exe -Value 'synthetic installer' -Encoding ascii
    $appHash = (Get-FileHash -LiteralPath (Join-Path $folder 'Trayvora-Rust.exe')).Hash
    $exeHash = (Get-FileHash -LiteralPath $exe).Hash
    $sums = Join-Path $stage 'SHA256SUMS'
    $sumLines = @("$((Get-FileHash -LiteralPath $zip).Hash.ToLowerInvariant())  $([IO.Path]::GetFileName($zip))", "$($exeHash.ToLowerInvariant())  $([IO.Path]::GetFileName($exe))")
    Set-Content -LiteralPath $sums -Value $sumLines -Encoding ascii
    @{success=$true;version='0.1.27'} | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $stage 'verify-package.json')
    $smoke = Join-Path $stage 'package-verification.json'
    @{installerExecuted=$true;sha256=$exeHash;applicationSha256=$appHash} | ConvertTo-Json | Set-Content -LiteralPath $smoke
    $publisher = Join-Path $PSScriptRoot 'publish-release.ps1'
    & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -VerifyOnly
    Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit ('f'*40) -VerifyOnly } 'Portable version/commit mismatch'
    @{installerExecuted=$false;sha256=$exeHash;applicationSha256=$appHash} | ConvertTo-Json | Set-Content -LiteralPath $smoke
    Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -VerifyOnly } 'verification'
    @{installerExecuted=$true;sha256=$exeHash;applicationSha256=('0'*64)} | ConvertTo-Json | Set-Content -LiteralPath $smoke
    Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -VerifyOnly } 'Portable application differs'
    @{installerExecuted=$true;sha256=$exeHash;applicationSha256=$appHash} | ConvertTo-Json | Set-Content -LiteralPath $smoke
    # Run the publisher against an in-process GitHub CLI double: no network and no real tags.
    $envNames = @('GITHUB_ACTIONS','GITHUB_REPOSITORY','GITHUB_SHA','GITHUB_EVENT_NAME','GITHUB_REF','GITHUB_SERVER_URL','GITHUB_RUN_ID')
    $savedEnv = @{}
    foreach ($name in $envNames) { $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name) }
    $fake = @{ repo='test-owner/test-repo'; commit=$commit; tag=$tag; tagged=$false; release=$null; writes=0; newer=$false; main=$commit }
    function gh {
        $global:LASTEXITCODE = 0
        $arguments = @($args)
        if ($arguments[0] -eq 'api' -and $arguments[1] -eq "repos/$($fake.repo)/git/ref/heads/main") { return $fake.main }
        if ($arguments[0] -eq 'api' -and $arguments[1] -eq "repos/$($fake.repo)/git/matching-refs/tags/trayvora-rust-v") {
            @{ref='refs/tags/trayvora-rust-v0.1.26';sha=('e'*40);type='commit'} | ConvertTo-Json -Compress
            if ($fake.tagged) { @{ref="refs/tags/$($fake.tag)";sha=$fake.commit;type='commit'} | ConvertTo-Json -Compress }
            if ($fake.newer) { @{ref='refs/tags/trayvora-rust-v0.1.28';sha=('d'*40);type='commit'} | ConvertTo-Json -Compress }
            return
        }
        if ($arguments[0] -eq 'api' -and $arguments[1] -eq "repos/$($fake.repo)/releases") {
            if ($fake.release) { $fake.release | ConvertTo-Json -Depth 8 -Compress }
            return
        }
        if ($arguments[0] -eq 'api' -and $arguments[1] -eq "repos/$($fake.repo)/releases/latest") {
            if (!$fake.release -or $fake.release.draft) { throw 'Fake latest requested before publication' }
            return $fake.tag
        }
        if ($arguments[0] -eq 'api' -and $arguments[2] -eq 'POST' -and $arguments[3] -eq "repos/$($fake.repo)/git/refs") {
            if ($fake.tagged -or "sha=$($fake.commit)" -notin $arguments -or "ref=refs/tags/$($fake.tag)" -notin $arguments) { throw 'Invalid tag creation' }
            $fake.tagged=$true; $fake.writes++; return "refs/tags/$($fake.tag)"
        }
        if ($arguments[0] -eq 'release' -and $arguments[1] -eq 'create') {
            if (!$fake.tagged -or $fake.release -or '--draft' -notin $arguments -or '--verify-tag' -notin $arguments) { throw 'Invalid draft creation' }
            $fake.release=@{id=123;tag_name=$fake.tag;draft=$true;prerelease=$false;assets=@()};$fake.writes++;return 'fake draft'
        }
        if ($arguments[0] -eq 'release' -and $arguments[1] -eq 'upload') {
            if (!$fake.release.draft -or '--clobber' -in $arguments) { throw 'Invalid upload' }
            foreach ($path in $arguments[5..($arguments.Count-1)]) {
                $name=[IO.Path]::GetFileName($path)
                if ($name -in $fake.release.assets.name) { throw 'Duplicate upload' }
                $digest=(Get-FileHash -LiteralPath $path).Hash.ToLowerInvariant()
                $fake.release.assets+=@{name=$name;digest="sha256:$digest";state='uploaded'}
            }
            $fake.writes++;return 'fake upload'
        }
        if ($arguments[0] -eq 'api' -and $arguments[2] -eq 'PATCH' -and $arguments[3] -eq "repos/$($fake.repo)/releases/123") {
            if (!$fake.release.draft -or $fake.release.assets.Count -ne 3 -or 'draft=false' -notin $arguments -or 'prerelease=false' -notin $arguments -or 'make_latest=true' -notin $arguments) { throw 'Invalid publication' }
            $fake.release.draft=$false;$fake.writes++;return 'fake public URL'
        }
        throw "Unexpected fake GitHub CLI invocation: $($arguments -join ' ')"
    }
    try {
        $env:GITHUB_ACTIONS='true';$env:GITHUB_REPOSITORY=$fake.repo;$env:GITHUB_SHA=$commit
        $env:GITHUB_EVENT_NAME='push';$env:GITHUB_REF='refs/heads/main';$env:GITHUB_SERVER_URL='https://github.com';$env:GITHUB_RUN_ID='123'
        & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -Repository $fake.repo
        Assert-Equal $fake.writes 4 'Tag, draft, upload, publish only once'
        Assert-Equal $fake.release.draft $false 'Published normal release'
        & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -Repository $fake.repo
        Assert-Equal $fake.writes 4 'Successful rerun has no writes'
        $fake.main='a'*40
        Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -Repository $fake.repo } 'Main advanced'
        $fake.main=$commit
        $fake.newer=$true
        Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -Repository $fake.repo } 'Newer release tag exists'
        $fake.newer=$false
        $fake.release.draft=$true
        $fake.release.assets[0].digest='sha256:' + ('0'*64)
        Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -Repository $fake.repo } 'Unexpected or mismatched asset'
        Assert-Equal $fake.writes 4 'No writes on stale or mismatched artifacts'
    } finally {
        Remove-Item Function:gh
        foreach ($name in $envNames) { [Environment]::SetEnvironmentVariable($name,$savedEnv[$name]) }
    }
    Add-Content -LiteralPath $exe -Value 'tampered'
    Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -VerifyOnly } 'checksums mismatch'
    Set-Content -LiteralPath (Join-Path $stage 'unexpected.txt') -Value 'unexpected'
    Assert-Throws { & $publisher -ArtifactRoot $stage -Tag $tag -Commit $commit -VerifyOnly } 'Unexpected release artifact contents'
} finally {
    $resolved = (Resolve-Path -LiteralPath $root).ProviderPath
    if ($resolved -ieq $root -and (Split-Path -Parent $resolved) -ieq [IO.Path]::GetTempPath().TrimEnd('\','/')) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
Write-Host 'Rust release CI tests passed.'
