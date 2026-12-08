# Development

How to build, package and release HimekoGit. The [README](../README.md) is for the people who use
the app.

## Layout

| Crate | Role |
|---|---|
| `crates/himeko-core` | Git CLI access and parsing, no UI |
| `crates/himeko-app` | The desktop app (binary `himeko-git`) |

## Build

Needs Rust (edition 2024) and git 2.38 or newer on PATH (`HIMEKO_GIT` overrides it).

```sh
cargo run -p himeko-app
cargo test
```

Before pushing, the checks CI runs (formatting settings in `rustfmt.toml`):

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
```

### Windows

```powershell
windows/build.ps1                                   # target/windows/HimekoGit-<version>-windows-x64.zip
windows/build.ps1 -Target aarch64-pc-windows-msvc   # the same for ARM64
```

The zip holds `himeko-git.exe`, which runs where it is unpacked. The exe carries the version from
`Cargo.toml` and the icon `windows/AppIcon.ico` when there is one. It is not signed, so
SmartScreen warns the first time it is opened on another PC.

The installer is made with [Velopack](https://velopack.io):

```powershell
dotnet tool install -g vpk --version 1.2.161   # once; the same version as the velopack crate
windows/make-setup.ps1                         # target/windows/Releases-x64/HimekoGit-win-Setup.exe
windows/make-setup.ps1 -Target aarch64-pc-windows-msvc
```

`Setup.exe` installs for the current user, with no admin rights, in `%LOCALAPPDATA%\HimekoGit`,
adds Start Menu and desktop shortcuts, and is uninstalled from Settings › Apps. It is not signed
either. Velopack refuses to pack a version that is already in `target/windows/Releases-<arch>`:
raise the version in `Cargo.toml` (or move that folder away) before making a new installer.

### macOS

```sh
macos/build.sh      # target/macos/HimekoGit.app (HIMEKO_UNIVERSAL=1: Apple silicon and Intel)
macos/make-dmg.sh   # target/macos/HimekoGit.dmg
```

`make-dmg.sh` signs with a Developer ID certificate and notarizes when the Mac has one (see the
script); otherwise the app stays ad-hoc signed. The icon is made from `macos/AppIcon.png`
(1024×1024) when there is one.

### Linux

GPUI builds against a few system libraries. On Debian and Ubuntu (the list CI installs):

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev \
    libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan-dev pkg-config
```

On Fedora, RHEL and AlmaLinux (with the CRB repository enabled there):

```sh
sudo dnf install libxkbcommon-devel libxkbcommon-x11-devel wayland-devel libxcb-devel \
    libX11-devel fontconfig-devel freetype-devel vulkan-loader-devel
```

In WSL, Mesa's drivers too, for the window to open: `mesa-vulkan-drivers mesa-dri-drivers
mesa-libEGL` (dnf).

The AppImage, made with Velopack like the Windows installer, x86_64 only:

```sh
linux/make-appimage.sh   # target/linux/Releases/HimekoGit.AppImage
```

The release builds it on the oldest supported Ubuntu, so it runs on older glibc too.

### The icon

`icon/AppIcon.svg` is the source. After changing it, run `scripts/make-icons.sh` (ImageMagick with
librsvg) and commit what it writes: `macos/AppIcon.png` (1024 px, also the Linux icon) and
`windows/AppIcon.ico` (16 to 256 px).

A release that starts a minor or a major version carries a special edition's icon instead of the
emblem; patches carry the emblem:

| Version | Icon | Files |
| --- | --- | --- |
| `x.0.0`, a major version | the first icon (from the initial commit) | `icon/editions/original/` |
| `x.y.0`, a minor version | Himeko's portrait (from 68f2705, released in 0.1.5) | `icon/editions/portrait/` |
| `x.y.z`, a patch | the emblem | `macos/AppIcon.png`, `windows/AppIcon.ico` |

The release workflow puts the edition's icon in place before it builds
(`scripts/use-edition-icon.sh <version>`), so the repository always holds the emblem: never commit
an edition's icon over it. To see an edition's icon in a local build, run the script, build, and
then `git checkout macos/AppIcon.png windows/AppIcon.ico`.

## Updates

A copy installed from a release (or a release's AppImage) updates itself from the GitHub
releases through Velopack (`crates/himeko-app/src/updater.rs`): it checks 30 seconds after it starts and then every 4 hours,
downloads in the background (unless turned off in Settings › About), and the **Update** button in
the title bar restarts into the new version; an update not applied that way is applied at the next
start. Delta packages are used only while they are smaller than the full package. Copies built
otherwise (`cargo run`, `windows/build.ps1`, `macos/build.sh`) never update.

`HIMEKO_FAKE_UPDATE=1` walks any copy through a check, a download and "ready" without the
network, to see the states in the app.

On macOS the app is only signed ad hoc, and updates are not tried on a Mac yet.

## CI and releases

GitHub Actions checks every push to `main` and every pull request: `cargo fmt --check`, then
clippy with warnings as errors, build and tests on Windows, macOS and Linux
(`.github/workflows/ci.yml`).

`main` takes changes through pull requests only, and only once the **CI** check has passed (the
repository's `main` ruleset); it cannot be force-pushed or deleted. **CI** is the one job to
require: it passes when the others passed, or were skipped because only documentation changed.
Admins can bypass the ruleset, for an emergency only.

Pushing a tag `v<version>`, the version in `Cargo.toml`, builds the Windows installers (x64 and
ARM64), the Mac disk image and the Linux AppImage, with the Velopack packages the updates come
from (channels `win`, `win-arm64`, `osx` and `linux`), and publishes them as a
[release](https://github.com/yukanoe/himeko-git/releases) (`.github/workflows/release.yml`).
A release goes through a pull request like any change:

1. On a branch `release/0.2.0`, raise the version in `Cargo.toml`, run `cargo build` so
   `Cargo.lock` follows, and commit both as `chore: release 0.2.0`.
2. Open a pull request and merge it once **CI** has passed.
3. Tag the merged commit on `main`, never the release branch (a squash or rebase merge gives
   `main` a different commit):

```sh
git switch main
git pull
git tag v0.2.0
git push origin v0.2.0
```

The workflow fails when the tag does not match the version in `Cargo.toml`. Before building, it
waits for **CI** on `main` to finish for the tagged commit, so the tag can be pushed right after
the merge. If that run fails, nothing is released and nothing retries by itself: fix `main` and
tag the fixed commit (the same version, deleting the old tag, since nothing was published), or,
for a failure of the runner, re-run CI and then the release workflow. A run that failed to start
cannot be re-run: run **CI** by hand on `main` instead (Actions › CI › Run workflow, or
`gh workflow run CI --ref main`). Runs on `main` are never cancelled by a later merge, so each
commit there gets its own result.

### Build caches

A workflow run can restore a cache saved on its own branch or tag, or on `main`, and nothing
else: a release tag cannot use the cache of the tag before it. So caches are saved on `main`
only. CI saves its own there and pull requests only read it. The release builds read caches that
`.github/workflows/cache.yml` (**Build cache**) makes on `main`, one per build (`release-windows-x64`,
`release-windows-arm64`, `release-macos`, `release-linux`), when `Cargo.lock` or a manifest
changes and once a day for a new stable Rust; it can also be run by hand from the Actions tab.
After a change to the dependencies, let **Build cache** finish before tagging, or the release
compiles them from nothing.

Each of its jobs builds exactly what the release builds, on the same runner and with the same
`CARGO_*` and `RUST*` variables, which are part of the cache key: change a release build, and
change it there too.

## Third-party licenses

`THIRD-PARTY-LICENSES.md` lists the licenses of every crate the app is built from, the Lucide
icons and bat's syntax definitions. It ships with the app (in the Mac app's
`Contents/Resources`, beside the exe on Windows). After changing dependencies, write it again:

```sh
python3 scripts/third-party-licenses.py
```
