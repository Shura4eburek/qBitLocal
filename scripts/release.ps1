<#
.SYNOPSIS
Builds the signed NSIS installer and publishes a GitHub release with latest.json for the updater.

.DESCRIPTION
Local release, no GitHub Actions. The updater signing key stays outside the repository:
pass -KeyPath or set TAURI_SIGNING_PRIVATE_KEY_PATH (and TAURI_SIGNING_PRIVATE_KEY_PASSWORD if
the key has one). The version comes from package.json and must match tauri.conf.json and Cargo.toml.

.EXAMPLE
.\scripts\release.ps1 -Notes notes.md            # build + publish
.\scripts\release.ps1 -Notes notes.md -DryRun    # build + latest.json, no upload
#>
param(
    [string]$KeyPath = $env:TAURI_SIGNING_PRIVATE_KEY_PATH,
    [Parameter(Mandatory)][string]$Notes,
    [string]$Repo = 'Shura4eburek/qBitLocal',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $root

$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$conf = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$cargo = (Select-String Cargo.toml -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if ($version -ne $conf -or $version -ne $cargo) {
    throw "Versions disagree: package.json=$version tauri.conf.json=$conf Cargo.toml=$cargo"
}
if (-not $KeyPath -or -not (Test-Path -LiteralPath $KeyPath)) { throw 'Updater key not found: pass -KeyPath or set TAURI_SIGNING_PRIVATE_KEY_PATH.' }
if (-not (Test-Path -LiteralPath $Notes)) { throw "Notes file '$Notes' not found." }
if (git status --porcelain) { throw 'Working tree is not clean.' }
$tag = "v$version"

$env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -LiteralPath $KeyPath -Raw).Trim()
if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '' }
npm run tauri build
if ($LASTEXITCODE -ne 0) { throw 'tauri build failed.' }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$nsis = Join-Path $target 'release/bundle/nsis'
$setupName = "qBitLocal_${version}_x64-setup.exe"
$setup = Join-Path $nsis $setupName
$sig = "$setup.sig"
if (-not (Test-Path $setup) -or -not (Test-Path $sig)) { throw "Missing $setupName or its .sig in $nsis." }

$latest = [ordered]@{
    version  = $version
    notes    = (Get-Content -LiteralPath $Notes -Raw).Trim()
    pub_date = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    platforms = [ordered]@{
        'windows-x86_64' = [ordered]@{
            signature = (Get-Content -LiteralPath $sig -Raw).Trim()
            url       = "https://github.com/$Repo/releases/download/$tag/$setupName"
        }
    }
}
# The bundle folder can be shared with other Tauri apps (one CARGO_TARGET_DIR): keep
# this release in its own folder so latest.json never overwrites another app's.
$out = Join-Path $target 'qbitlocal-release'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item $setup, $sig $out -Force
$setup = Join-Path $out $setupName
$sig = "$setup.sig"
$latestPath = Join-Path $out 'latest.json'
$latest | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $latestPath
Write-Host "Built $setupName and latest.json in $out"

if ($DryRun) { Write-Host 'Dry run: nothing uploaded.'; return }
git tag -a $tag -m "qBitLocal $version"
git push origin $tag
gh release create $tag $setup $sig $latestPath --repo $Repo --title "qBitLocal $version" --notes-file $Notes
if ($LASTEXITCODE -ne 0) { throw 'gh release create failed.' }
Write-Host "Published $tag"
