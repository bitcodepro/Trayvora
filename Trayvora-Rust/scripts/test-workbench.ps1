param([string]$Exe = "Trayvora.exe")
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if (Get-Process -Name Trayvora -ErrorAction SilentlyContinue) { throw 'Quit Trayvora before starting isolated UI tests.' }
    $env:TARGET_EXE = (Resolve-Path -LiteralPath $Exe).Path
    $env:TEST_CX = (Get-Command codex.exe).Source
    $env:TEST_CL = (Get-Command claude.exe).Source
    $env:TEST_GIT = (Get-Command git.exe).Source
    $env:TEST_ID = [guid]::NewGuid().ToString('N')
    $runtime = Join-Path $pwd '.runtime'
    [void][IO.Directory]::CreateDirectory($runtime)
    if ((Get-Item -LiteralPath $runtime -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing redirected test directory.' }
    $root = Join-Path $runtime ('wb-' + $env:TEST_ID)
    if (Test-Path -LiteralPath $root) { throw 'Test directory already exists.' }
    $env:CLI_CHECK_ROOT = $root
    $env:TMP=$env:TEMP=$runtime
    $env:NODE_DISABLE_COMPILE_CACHE='1'
    try {
        & node.exe ./scripts/test-workbench.mjs
        if ($LASTEXITCODE) { throw 'Isolated WebView2 test failed.' }
    } finally {
        if ((Test-Path -LiteralPath $root) -and (Resolve-Path -LiteralPath $root).Path -eq (Join-Path $runtime ('wb-' + $env:TEST_ID)) -and
            !((Get-Item -LiteralPath $root -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            for ($i=0; $i -lt 10; $i++) {
                Start-Sleep -Milliseconds 500
                try { Remove-Item -LiteralPath $root -Recurse -Force; break }
                catch { if ($i -eq 9) { throw } }
            }
        }
    }
} finally {
    Pop-Location
}