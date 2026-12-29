# Select a release version without creating tags or modifying the repository.
function Get-RustReleaseTag {
    param(
        [string]$EventName, [string]$Ref, [bool]$PublishRequested,
        [string]$CommitMessage, [string[]]$Tags, [string[]]$HeadTags
    )
    $pattern = '^trayvora-rust-v(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'
    if ($EventName -eq 'push' -and $Ref.StartsWith('refs/tags/trayvora-rust-v')) {
        $tag = $Ref.Substring('refs/tags/'.Length)
        if ($tag -notmatch $pattern) { throw "Invalid release tag: $tag" }
        return $tag
    }
    if ($Ref -ne 'refs/heads/main') {
        if ($EventName -eq 'workflow_dispatch' -and $PublishRequested) { throw 'Publish only from main.' }
        return
    }
    if (!(($EventName -eq 'push' -and $CommitMessage -notmatch '\[skip release\]') -or
          ($EventName -eq 'workflow_dispatch' -and $PublishRequested))) { return }
    $prefix = 'trayvora-rust-v'
    $versions = @($Tags | Where-Object { $_ -match $pattern } | ForEach-Object {
        [version]$_.Substring($prefix.Length)
    } | Sort-Object -Descending)
    $headVersions = @($HeadTags | Where-Object { $_ -match $pattern } | ForEach-Object {
        [version]$_.Substring($prefix.Length)
    } | Sort-Object -Descending)
    # Reuse the newest tag on a rerun of the exact same revision, never publish it again under a new number.
    if ($headVersions.Count -and $versions.Count -and $headVersions[0] -eq $versions[0]) {
        return "$prefix$($headVersions[0])"
    }
    if (!$versions.Count) { throw 'No prior Rust release tag found; create an explicit initial version tag.' }
    $latest = $versions[0]
    if ($latest.Build -ge 999999999) { throw 'Patch version exhausted.' }
    return "$prefix$($latest.Major).$($latest.Minor).$($latest.Build + 1)"
}
