param([Parameter(Mandatory)][string]$ReportPath)
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$report = Get-Content -LiteralPath $ReportPath -Raw | ConvertFrom-Json
if ((Get-FileHash -LiteralPath $report.installer -Algorithm SHA256).Hash -ne $report.sha256) {
    throw 'Installer checksum mismatch.'
}


function Assert-Publisher([string]$Path) {
    if (!$report.signerThumbprint) { return }
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $report.signerThumbprint -or
        !$signature.TimeStamperCertificate) { throw "Publisher or timestamp mismatch for $Path." }
}
Assert-Publisher $report.installer
$runtime = Join-Path $project '.runtime'
$fixture = Join-Path $runtime ('installer-smoke-' + [guid]::NewGuid().ToString('N'))
$install = Join-Path $fixture 'app'
$profile = Join-Path $fixture 'profile'
New-Item -ItemType Directory -Path $fixture | Out-Null
$env:TEMP = $fixture
$env:TMP = $fixture
try {
    $installer = Start-Process -FilePath $report.installer -ArgumentList "/S /D=$install" -WindowStyle Hidden -PassThru
    if (!$installer.WaitForExit(180000)) { $installer.Kill($true); throw 'Installer timed out.' }
    if ($installer.ExitCode -ne 0) { throw "Installation failed with exit code $($installer.ExitCode)." }
    $null = & (Join-Path $PSScriptRoot 'verify-resources.ps1') -Project $project -ResourceRoot $install
    $installedExe = Join-Path $install 'Trayvora-Rust.exe'
    if (!$report.installedApplicationSha256 -or (Get-FileHash -LiteralPath $installedExe).Hash -ne $report.installedApplicationSha256) {
        throw 'Installed application checksum mismatch.'
    }
    Assert-Publisher $installedExe
    if ($report.channelSha256 -and (Get-FileHash -LiteralPath (Join-Path $install 'update-channel.json')).Hash -ne $report.channelSha256) {
        throw 'Installed public update policy does not match the packaged policy.'
    }
    $info = [Diagnostics.ProcessStartInfo]::new((Join-Path $install 'Trayvora-Rust.exe'), '--mcp')
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.Environment['TRAYVORA_RUST_DATA_DIR'] = $profile
    $info.Environment['TEMP'] = $fixture
    $info.Environment['TMP'] = $fixture
    $app = [Diagnostics.Process]::Start($info)
    try {
        $output = $app.StandardOutput.ReadToEndAsync()
        $errorText = $app.StandardError.ReadToEndAsync()
        $app.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}')
        $app.StandardInput.WriteLine('{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}')
        $app.StandardInput.Close()
        if (!$app.WaitForExit(30000)) { $app.Kill($true); throw 'Installed Trayvora MCP did not exit.' }
        if ($app.ExitCode -ne 0) { throw "Installed Trayvora failed: $($errorText.GetAwaiter().GetResult())" }
        $responses = $output.GetAwaiter().GetResult() -split '\r?\n' | Where-Object { $_ } | ConvertFrom-Json
        $tools = ($responses | Where-Object id -eq 2).result.tools.name
        if ($tools -notcontains 'get_appearance' -or $tools -notcontains 'transcribe_audio') {
            throw 'Installed Trayvora did not advertise the expected MCP tools.'
        }
    }
    finally { $app.Dispose() }
    $whisper = Start-Process -FilePath (Join-Path $install 'whisper/whisper-cli.exe') -ArgumentList '--help' -WindowStyle Hidden -PassThru
    if (!$whisper.WaitForExit(15000)) { $whisper.Kill($true); throw 'Installed Whisper timed out.' }
    if ($whisper.ExitCode -ne 0) { throw "Installed Whisper failed to start: $($whisper.ExitCode)." }
}
finally {
    $uninstaller = Join-Path $install 'uninstall.exe'
    if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
        $cleanup = Start-Process -FilePath $uninstaller -ArgumentList "/S _?=$install" -WindowStyle Hidden -PassThru
        if (!$cleanup.WaitForExit(60000)) { $cleanup.Kill($true); throw 'Uninstall timed out.' }
        if ($cleanup.ExitCode -ne 0) { throw "Uninstall failed with exit code $($cleanup.ExitCode)." }
    }
    $resolved = (Resolve-Path -LiteralPath $fixture).ProviderPath
    if ($resolved -ieq $fixture -and (Split-Path -Parent $resolved) -ieq $runtime) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
$report.installerExecuted = $true
$report | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $ReportPath -Encoding utf8
Write-Output 'Installer smoke passed. Trayvora MCP started, resource hashes match, and Whisper loads its bundled DLLs.'
