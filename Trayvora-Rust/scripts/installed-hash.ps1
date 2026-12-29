param([Parameter(Mandatory)][string]$Application,
      [Parameter(Mandatory)][string]$Installer,
      [string]$CertificateThumbprint)
$ErrorActionPreference = 'Stop'

# Tauri restores UNK in the standalone EXE after packaging. For unsigned builds
# the only permitted payload change is the three bytes of the NSIS marker.
if (!$CertificateThumbprint) {
    $sha = & node.exe -e @'
const fs = require('node:fs');
const crypto = require('node:crypto');
const data = fs.readFileSync(process.argv[1]);
const tag = Buffer.from('__TAURI_BUNDLE_TYPE_VAR_UNK');
const i = data.indexOf(tag);
if (i < 0 || i !== data.lastIndexOf(tag)) throw Error('Unexpected Tauri bundle marker');
data.write('NSS', i + tag.length - 3, 'ascii');
console.log(crypto.createHash('sha256').update(data).digest('hex').toUpperCase());
'@ $Application
    if ($LASTEXITCODE -or $sha -notmatch '^[0-9A-F]{64}$') { throw 'Failed to derive NSIS payload checksum.' }
    return $sha
}

# Authenticode timestamps can differ between independent signing operations.
# Read the actual signed payload, require its publisher and bind its exact hash.
$seven = Join-Path $env:ProgramFiles '7-Zip\7z.exe'
if (!(Test-Path -LiteralPath $seven -PathType Leaf)) { throw 'Install 7-Zip to verify signed NSIS payloads.' }
$runtime = (Resolve-Path (Join-Path $PSScriptRoot '../.runtime')).Path
$temp = Join-Path $runtime ('nsis-check-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp | Out-Null
try {
    & $seven e $Installer "-o$temp" 'Trayvora-Rust.exe' -y | Out-Null
    if ($LASTEXITCODE) { throw 'Failed to extract signed application.' }
    $file = Join-Path $temp 'Trayvora-Rust.exe'
    $sig = Get-AuthenticodeSignature -LiteralPath $file
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $CertificateThumbprint -or !$sig.TimeStamperCertificate) {
        throw 'Invalid signature on embedded application.'
    }
    (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
} finally {
    if ((Resolve-Path -LiteralPath $temp).Path -eq $temp -and (Split-Path -Parent $temp) -eq $runtime) {
        Remove-Item -LiteralPath $temp -Recurse -Force
    }
}
