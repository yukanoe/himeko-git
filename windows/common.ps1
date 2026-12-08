# Shared by windows/build.ps1 and windows/make-setup.ps1 (dot-sourced, from the repository root).

# Builds himeko-git.exe in release for $Target (empty: this PC) and returns its path.
function Build-HimekoApp([string]$Target) {
    $cargo = @('build', '--release', '-p', 'himeko-app')
    if ($Target) { $cargo += @('--target', $Target) }
    Write-Host '==> Build'
    cargo @cargo
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    if ($Target) { "target/$Target/release/himeko-git.exe" } else { 'target/release/himeko-git.exe' }
}

# The version in [workspace.package] of Cargo.toml.
function Get-HimekoVersion {
    $inPackage = $false
    foreach ($line in Get-Content Cargo.toml) {
        if ($line -match '^\[') { $inPackage = $line -eq '[workspace.package]' }
        elseif ($inPackage -and $line -match '^version\s*=\s*"(.+)"') { return $Matches[1] }
    }
    throw 'no version in [workspace.package] of Cargo.toml'
}

# x64 or arm64, for $Target (empty: this PC).
function Get-HimekoArch([string]$Target) {
    switch -Wildcard ($Target) {
        'aarch64-*' { 'arm64' }
        'x86_64-*' { 'x64' }
        '' { if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' } }
        default { throw "not a Windows target this script knows: $Target" }
    }
}
