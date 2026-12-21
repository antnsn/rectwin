# Builds dist\rectwin-<version>-x64-setup.exe.
#   pwsh installer\build.ps1
# Needs Inno Setup 6:  winget install JRSoftware.InnoSetup

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent

$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $iscc = @(
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) {
    throw 'Inno Setup 6 not found. Install it with: winget install JRSoftware.InnoSetup'
}

Push-Location $root
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

    $meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    $version = ($meta.packages | Where-Object name -eq 'rectwin').version
    if (-not $version) { throw 'could not read the version from Cargo.toml' }

    & $iscc /Q "/DAppVersion=$version" installer\rectwin.iss
    if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }

    $setup = Get-Item "dist\rectwin-$version-x64-setup.exe"
    '{0}  ({1:N0} bytes)' -f $setup.FullName, $setup.Length
}
finally {
    Pop-Location
}
