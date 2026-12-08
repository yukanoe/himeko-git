# Contributing to HimekoGit

Thanks for wanting to help with HimekoGit! This page explains what kinds of contributions fit, and
what makes an issue or a pull request easy to accept. Questions about it are welcome in an issue.

## 1. Features: keep it simple (KISS)

HimekoGit is a Git GUI kept [as simple as it can be](README.md#philosophy-keep-it-simple). A feature
has to earn its place: **when in doubt, it stays out.**

You can open an issue to talk it over first, or go straight to a pull request if you are confident.
If you can, saying the following makes a feature easier to consider:

- **The everyday Git task it is for**, and how you do that task today (in the app, or on the command
  line).
- **Why it belongs in HimekoGit** rather than in the command line or another tool. A built-in
  terminal, an issue tracker, pull request review and hosting integrations are out of scope.
- **The smallest version that would do.** One setting, one button or one menu item is better than a
  new panel.

Features that rewrite history or touch the server in risky ways stay **off by default** and **ask
before they run**, like rebase and force push today. Every Git operation runs the `git` CLI; the app
does not add a Git engine of its own.

Opening a pull request first is fine. It is judged by the same bar as an issue would be, so if you
are unsure whether a feature fits, an issue first can save you the work.

## 2. Performance: improvements always welcome

Making HimekoGit faster, lighter or easier on the battery needs no discussion first. Examples:
startup time, how quickly large repositories load, memory use, and CPU use while the app is idle.
Pull requests for these are always welcome.

## 3. Evidence: the clearer, the better

Issues and pull requests with clear evidence are easier to understand and to act on. None of it is
required, but the following helps a lot:

**Bug reports**
- HimekoGit version (Settings › About), OS and version, and the `git --version`.
- Steps to reproduce, from a fresh start if you can, with what you expected and what happened.
- A screenshot or recording for UI problems, and any error message as text.

**Performance issues and pull requests**
- **Before and after numbers**, measured the same way on the same machine, preferably from
  **release** builds (`cargo build --release`) rather than debug builds.
- **How you measured**: the tool (Task Manager, `perf`, Instruments, a timer in the code…), how
  long, and how many runs.
- **Where the time goes** when you know: a profile, a flame graph or per-thread numbers.

[#8](https://github.com/yukanoe/himeko-git/pull/8) is an example: what was slow, why, the fix, and a
before/after table.

## Pull requests

- Fill in the [pull request template](.github/pull_request_template.md).
- Write the title as one line in Angular style, e.g. `feat(history): search by author` or `fix:
  ...`.
- Keep each pull request to one change. CI (format, clippy, tests on Windows, macOS and Linux) has
  to pass before a merge.
- Building and running the app: [docs/development.md](docs/development.md).
