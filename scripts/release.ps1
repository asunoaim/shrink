# Run through the Release workflow on the hosted Windows runner.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:GITHUB_REF -ne 'refs/heads/main' -or $env:GITHUB_REPOSITORY -ne 'asunoaim/shrink') {
    throw 'Publish from Actions > Release on main.'
}
$Repo = $env:GITHUB_REPOSITORY
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$tag = "v$version"
$notesFile = "docs/releases/$version.md"
if (-not (Test-Path $notesFile)) { throw "Write the release notes first: $notesFile" }
if (git status --porcelain) { throw 'Commit your changes first.' }
if (-not (Test-Path src-tauri/ffmpeg/ffmpeg.exe)) { throw 'Run scripts/fetch-ffmpeg.ps1 first.' }

python scripts/check_public.py
if ($LASTEXITCODE -ne 0) { throw 'Publication checks failed.' }
if (-not $env:TAURI_SIGNING_PRIVATE_KEY) { throw 'Missing signing key.' }
npx tauri build
if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }

$bundle = 'src-tauri/target/release/bundle/nsis'
$setupName = "shrink_${version}_x64-setup.exe"
$setup = Join-Path $bundle $setupName
$sig = "$setup.sig"

# Inspect the actual payload before publishing anything.
$inspection = Join-Path $env:RUNNER_TEMP (New-Guid).ToString()
7z x $setup "-o$inspection" shrink.exe -y
if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect installer.' }
python scripts/check_public.py --binary (Join-Path $inspection 'shrink.exe') $setup
if ($LASTEXITCODE -ne 0) { throw 'Installer failed publication checks.' }

# the file installed copies read to find updates
$notes = Get-Content $notesFile -Raw
$latest = [ordered]@{
    version   = $version
    notes     = $notes
    pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            signature = (Get-Content $sig -Raw).Trim()
            url       = "https://github.com/$Repo/releases/download/$tag/$setupName"
        }
    }
}
$latestJson = Join-Path $bundle 'latest.json'
$latest | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $latestJson

# GPL: ship the source of the bundled ffmpeg alongside the binary
$ffVersion = ((Get-Content src-tauri/ffmpeg/VERSION.txt -Raw) -replace '^ffmpeg-([\d.]+)-.*$', '$1').Trim()
$ffSource = Join-Path $env:TEMP "ffmpeg-$ffVersion.tar.xz"
if (-not (Test-Path $ffSource)) {
    curl.exe -sSL -o $ffSource "https://ffmpeg.org/releases/ffmpeg-$ffVersion.tar.xz"
}
$ffReadme = Join-Path $env:TEMP 'ffmpeg-build-components.txt'
Copy-Item src-tauri/ffmpeg/README-ffmpeg.txt $ffReadme -Force

gh release create $tag --target $env:GITHUB_SHA --repo $Repo --title "shrink $version" --notes-file $notesFile `
    $setup $sig $latestJson $ffSource $ffReadme
if ($LASTEXITCODE -ne 0) { throw 'Publishing failed.' }
Write-Host "Published $tag"
