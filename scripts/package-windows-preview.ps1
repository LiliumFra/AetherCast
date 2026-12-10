# SPDX-License-Identifier: GPL-3.0-only
# Adapted packaging approach from jonathanmanchego/midulive windows-port,
# scripts/package.ps1 at c2d4ad9bbf133b62d1d7cf4514d1055cde09fbef.
# Local preview only: no signing, installer, release, credentials or upload.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:OS -ne 'Windows_NT') { throw 'Requires Windows with Rust MSVC and Visual Studio build tools.' }
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $root
try {
    $manifest = Join-Path $root 'crates\windows-platform\Cargo.toml'
    $match = Select-String -LiteralPath $manifest -Pattern '^version = "([0-9]+\.[0-9]+\.[0-9]+)"$' | Select-Object -First 1
    if (-not $match) { throw 'Cannot determine preview package version.' }
    $version = $match.Matches[0].Groups[1].Value
    $target = 'x86_64-pc-windows-msvc'
    $targetDir = Join-Path $root 'target'
    & cargo build --release --locked -p aethercast-windows-platform --features studio-ui --example studio_ui --target $target --target-dir $targetDir
    if ($LASTEXITCODE -ne 0) { throw 'Windows preview build failed; no package created.' }
    $exe = Join-Path $targetDir "$target\release\examples\studio_ui.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Expected preview executable missing.' }

    # Never remove or overwrite an earlier build/package. Use a unique session.
    $id = [Guid]::NewGuid().ToString('N')
    $out = Join-Path $root "dist\windows-preview-$id"
    New-Item -ItemType Directory -Path $out | Out-Null
    $stage = Join-Path $out 'AetherCast'
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'AetherCast.exe')
    foreach ($notice in @('LICENSE','NOTICE.md','TRADEMARKS.md','THIRD_PARTY_LICENSES.md')) {
        Copy-Item -LiteralPath (Join-Path $root $notice) -Destination $stage
    }
    $sourceRef = & git rev-parse HEAD
    if ($LASTEXITCODE -ne 0) { throw 'Cannot identify source revision.' }
    @(
        'AetherCast experimental Windows studio preview.'
        'Based on Midulive by midudev (https://github.com/midudev/midulive).'
        "Source revision: $sourceRef"
        'Source repository: https://github.com/LiliumFra/AetherCast'
        'Unsigned local evaluation package; not an official release.'
        'Third-party notices must be regenerated and verified before redistribution.'
        'Do not distribute binaries until license and runtime validation is complete.'
    ) | Set-Content -LiteralPath (Join-Path $stage 'PREVIEW.txt') -Encoding UTF8
    $zip = Join-Path $out "AetherCast-$version-windows-x64-preview.zip"
    Compress-Archive -LiteralPath $stage -DestinationPath $zip
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$zip.sha256", "$hash  $(Split-Path -Leaf $zip)`n")
    Write-Host "Local preview package: $zip"
    Write-Warning 'Unsigned and unvalidated for redistribution. No release or upload was performed.'
} finally {
    Pop-Location
}
