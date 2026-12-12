# Generate desktop icons from the current logo. Tauri also emits mobile folders.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
$temp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
try {
    npx tauri icon assets/icon.svg --output $temp
    if ($LASTEXITCODE) { throw 'Icon generation failed.' }
    Get-ChildItem -LiteralPath $temp -File | Copy-Item -Destination src-tauri/icons
} finally {
    Pop-Location
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Recurse -Force }
}
