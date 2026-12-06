# Empaqueta un ZIP portable con el .exe, README y licencias.
# Uso: powershell -ExecutionPolicy Bypass -File scripts\package.ps1

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build falló" }

$dist = Join-Path "dist" "rgb-lite-$version"
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Path $dist -Force | Out-Null

Copy-Item "target\release\rgb-lite.exe" $dist
Copy-Item "README.md", "TESTING.md", "LICENSE", "config.example.json", "THIRD_PARTY_NOTICES.md" $dist
if (Test-Path "assets\pawnio\COPYING.LGPL-2.1") {
    New-Item -ItemType Directory -Path (Join-Path $dist "licenses") -Force | Out-Null
    Copy-Item "assets\pawnio\COPYING.LGPL-2.1" (Join-Path $dist "licenses")
}

$zip = Join-Path "dist" "rgb-lite-$version-portable.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $dist "*") -DestinationPath $zip

Write-Host "Listo: $zip"
