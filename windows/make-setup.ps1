# Builds the app and makes its installer with Velopack:
# target/windows/Releases-<arch>/HimekoGit-win[-arm64]-Setup.exe. It installs for the current user
# (no admin rights) in %LOCALAPPDATA%\HimekoGit, with a Start Menu and a desktop shortcut, and
# uninstalls from Settings > Apps. The same folder gets a portable zip and the package
# (.nupkg, releases.*.json) that updates would come from.
#   windows/make-setup.ps1                                   this PC's architecture
#   windows/make-setup.ps1 -Target aarch64-pc-windows-msvc   ARM64
# Needs vpk, the same version as the velopack crate in crates/himeko-app/Cargo.toml:
#   dotnet tool install -g vpk --version 1.2.161
# Nothing is signed: SmartScreen warns when Setup.exe is opened on another PC.
param([string]$Target)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
. windows/common.ps1

if (-not (Get-Command vpk -ErrorAction SilentlyContinue)) {
    throw 'no vpk: dotnet tool install -g vpk --version 1.2.161'
}
$arch = Get-HimekoArch $Target
$exe = Build-HimekoApp $Target

Write-Host '==> Pack'
$version = Get-HimekoVersion
$publish = "target/windows/publish-$arch"
$releases = "target/windows/Releases-$arch"
if (Test-Path $publish) { Remove-Item -Recurse -Force $publish }
New-Item -ItemType Directory -Force $publish | Out-Null
Copy-Item $exe, LICENSE, NOTICE, THIRD-PARTY-LICENSES.md $publish

$vpk = @('pack', '-u', 'HimekoGit', '-v', $version, '-p', $publish, '-e', 'himeko-git.exe',
    '--packTitle', 'HimekoGit', '-o', $releases, '-r', "win-$arch")
# x64 keeps Velopack's default channel ("win"); ARM64 gets its own
if ($arch -eq 'arm64') { $vpk += @('-c', 'win-arm64') }
if (Test-Path windows/AppIcon.ico) { $vpk += @('-i', 'windows/AppIcon.ico') }
else { Write-Warning 'no windows/AppIcon.ico: Setup.exe and the shortcuts get the generic icon' }
vpk @vpk
if ($LASTEXITCODE -ne 0) { throw "vpk pack failed ($LASTEXITCODE)" }
Remove-Item -Recurse -Force $publish
Get-ChildItem $releases -Filter *Setup.exe | ForEach-Object { Write-Host "$($_.FullName) (version $version, $arch)" }
