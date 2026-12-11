<img src="icon/AppIcon.svg" alt="" width="96" height="96">

# HimekoGit

[![CI](https://github.com/yukanoe/himeko-git/actions/workflows/ci.yml/badge.svg)](https://github.com/yukanoe/himeko-git/actions/workflows/ci.yml)

A small, fast Git client for Windows, macOS and Linux, written in Rust. Website:
[himekogit.yukanoe.org](https://himekogit.yukanoe.org).

<img alt="The history of a repository with its branches, tags and a commit's diff" src="docs/screenshots/1-history.png" />

## Philosophy: keep it simple

*Himeko* (姫子) is Japanese for "little princess". A little princess does not try to do
everything: she keeps to her own role and does it well. HimekoGit is the same, a Git GUI kept as
simple as it can be (KISS: keep it simple, stupid).

- It does the everyday Git work and leaves the rest to the command line: no built-in terminal,
  issue tracker, pull request review or hosting integration.
- Git itself does the work: every operation runs the `git` CLI, so the app adds no Git engine of
  its own and behaves as Git does.
- Safe by default: what rewrites history or touches the server in risky ways (rebase, force push,
  either of them on the default branch) is off until turned on in Settings, and asks before it runs.
- A feature has to earn its place: when in doubt, it stays out.

## Features

- **History:** view and search history and diffs, file history; find text in a diff, hide
  whitespace-only changes, see a changed picture before and after; compare a branch with another
  branch or a tag.
- **Branches and tags:** checkout, create, rename and delete, also on a remote; merge, rebase
  (when turned on; the default branch only if allowed too) and reset, with conflict resolution.
- **Remotes:** fetch (also every 30 minutes, quietly; how often is a setting), pull (fast-forward
  only unless rebase is turned on) and push (force with lease only when turned on, never to the
  default branch unless allowed; these settings are all off by default); add, edit and remove
  remotes, copy their URL.
- **Local changes:** stage, unstage or discard whole files or single hunks, commit; stashes;
  submodules.
- **Worktrees:** the other worktrees of a repository (made on the command line or by another
  tool) are listed to open or delete; a branch checked out in one is marked and opens it.
- **Settings › Git:** the global name, email, line endings and commit signing (GPG or SSH; it
  checks that GnuPG is installed and can make a signing key).

Credential helpers and SSH config work as on the command line. Network operations run with no
terminal to prompt on and can be cancelled from the toolbar.

## Screenshots

| Local changes, staged or discarded hunk by hunk | The light theme |
|---|---|
| <img alt="Local changes with two hunks to stage or discard, a staged file and the commit message" src="docs/screenshots/2-local-changes.png" /> | <img alt="The history in the light theme, with the diff of a new file" src="docs/screenshots/3-history-light.png" /> |

<img width="600" alt="Settings › Appearance: theme, window material, background colour and picture" src="docs/screenshots/4-settings-appearance.png" />

The screenshots show made-up repositories.

## Install

HimekoGit needs [Git](https://git-scm.com) 2.38 or newer. Download it from the
[website](https://himekogit.yukanoe.org) or the
[latest release](https://github.com/yukanoe/himeko-git/releases/latest):

| System | Download |
|---|---|
| Windows (x64) | [HimekoGit-win-Setup.exe](https://github.com/yukanoe/himeko-git/releases/latest/download/HimekoGit-win-Setup.exe) |
| Windows on ARM | [HimekoGit-win-arm64-Setup.exe](https://github.com/yukanoe/himeko-git/releases/latest/download/HimekoGit-win-arm64-Setup.exe) |
| macOS (Apple silicon and Intel) | [HimekoGit-macos.dmg](https://github.com/yukanoe/himeko-git/releases/latest/download/HimekoGit-macos.dmg) |
| Linux (x86_64) | [HimekoGit.AppImage](https://github.com/yukanoe/himeko-git/releases/latest/download/HimekoGit.AppImage) |

**Windows:** the installer needs no admin rights and installs for the current user only. Uninstall
the app from Settings › Apps. The app is not signed yet, so the first time SmartScreen may say
"Windows protected your PC": click **More info**, then **Run anyway**.

**macOS:** open the disk image and drag HimekoGit to Applications. The app is not notarized yet,
so macOS blocks it the first time ("cannot be opened" or "is damaged"). Clear the flag once in
Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/HimekoGit.app
```

Or open it with right-click › Open, or go to System Settings › Privacy & Security › Open Anyway.

**Linux:** make the AppImage executable and run it; it needs no installing:

```sh
chmod +x HimekoGit.AppImage
./HimekoGit.AppImage
```

## Updates

HimekoGit downloads new versions in the background. When one is ready, an **Update** button
appears in the title bar: click it to restart, or it is applied the next time the app starts.
Settings › About checks on demand and turns automatic downloads off.

## Repositories in WSL

On Windows, a repository inside a WSL 2 distribution (`\\wsl.localhost\Ubuntu\home\…`) is read
with the distribution's own `git`, run inside WSL: the Windows `git` reads WSL files through a slow
file share. That `git` uses WSL's settings and sign-ins, as the command line and agents in WSL
do: sign in there (for example `gh auth login`) if a fetch or push says access was denied. The
distribution needs Git 2.38 or newer too.

To use the Windows `git` and its sign-ins instead, choose Settings › Git › Repositories in WSL ›
In Windows. Either way, WSL files cannot be watched: changes made outside the app show when its
window gets focus, or with F5.

## Shortcuts

Ctrl on Windows and Linux, Cmd on macOS.

| Keys | Does |
|---|---|
| F5, Ctrl+R | Read the repository again |
| Ctrl+F | Search the history (Enter: next match, Shift+Enter: previous) |
| Ctrl+Alt+F (Cmd+Option+F), Esc | Find text in the diff shown (Enter: next match, Shift+Enter: previous), close it |
| Up, Down | Select the previous or next commit |
| Enter, Right, double-click, Ctrl+Shift+E | Give the selected commit's (or a comparison's) files and diffs the whole window |
| Left, Esc, Ctrl+Shift+E | Go back from the whole window (Left keeps a comparison open) |
| Esc | Close a branch comparison, back to the history |
| Ctrl+1, Ctrl+2 | Show the history, the local changes |
| Ctrl+Enter | Commit (in the message box) |
| Ctrl+B | New branch at the selected commit |
| Ctrl+Shift+F, Ctrl+Shift+L, Ctrl+Shift+P | Fetch, pull, push |
| Ctrl+O | Open a repository |

## Building from source

See [docs/development.md](docs/development.md): building, packaging, releases and the checks CI
runs.

## Contributing

Issues and pull requests are welcome. What fits (features kept simple, performance work at any
time) and what helps them along: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

HimekoGit is licensed under the [Apache License, Version 2.0](LICENSE).
Copyright 2026 kirishimayuu and yukanoe; see [NOTICE](NOTICE). The licenses of the open-source
components it is built from are in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
