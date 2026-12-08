# Builds the app and packs it in target/windows/HimekoGit-<version>-windows-<arch>.zip: one
# himeko-git.exe that runs where it is unpacked (git must be on PATH, or HIMEKO_GIT set).
# windows/make-setup.ps1 makes an installer instead.
#   windows/build.ps1                                   this PC's architecture
#   windows/build.ps1 -Target aarch64-pc-windows-msvc   ARM64 (rustup target add aarch64-pc-windows-msvc)
# The exe carries the version from Cargo.toml, and the icon windows/AppIcon.ico when there is one.
param([string]$Target)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
. windows/common.ps1

$arch = Get-HimekoArch $Target
$exe = Build-HimekoApp $Target

Write-Host '==> Pack'
$version = Get-HimekoVersion
if (-not (Test-Path windows/AppIcon.ico)) { Write-Warning 'no windows/AppIcon.ico: the exe gets the generic icon' }
$out = 'target/windows'
$name = "HimekoGit-$version-windows-$arch"
$stage = Join-Path $out $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $exe $stage
Copy-Item README.md, LICENSE, NOTICE, THIRD-PARTY-LICENSES.md $stage
$zip = Join-Path $out "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path "$stage/*" -DestinationPath $zip
Remove-Item -Recurse -Force $stage
Write-Host "$zip (version $version, $arch)"
