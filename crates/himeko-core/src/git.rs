use std::ffi::OsStr;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

/// Oldest git that HimekoGit supports.
pub const MINIMUM_VERSION: (u32, u32) = (2, 38);

/// The `git` chosen in the settings, if any (see [`set_git_path`]).
static CHOSEN: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Absolute path of `git`: `$HIMEKO_GIT`, else the one chosen with [`set_git_path`] (while it is
/// still there), else the first `git` on PATH (looked up once per process).
///
/// Always absolute, so a `git` executable inside the opened repository is never picked up.
pub fn git_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HIMEKO_GIT").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    let chosen = CHOSEN.read().ok().and_then(|c| c.clone()).filter(|p| p.is_file());
    chosen.or_else(|| default_git_path().map(Path::to_path_buf))
}

/// The first `git` on PATH.
pub fn default_git_path() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| find_on_path("git", std::env::var_os("PATH").as_deref())).as_deref()
}

/// Runs every later git command with `path` (`None`: the first on PATH again).
pub fn set_git_path(path: Option<PathBuf>) {
    if let Ok(mut chosen) = CHOSEN.write() {
        *chosen = path;
    }
}

/// Whether `$HIMEKO_GIT` names the git, overriding any choice.
pub fn git_path_from_env() -> bool {
    std::env::var_os("HIMEKO_GIT").is_some_and(|p| !p.is_empty())
}

/// Every git found on this machine: each one on PATH, then the usual install places (Homebrew,
/// Xcode, Git for Windows) that an app started from the Finder or the Start menu does not have on
/// its PATH. The same executable reached twice (a link) is listed once.
pub fn installations() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |p: PathBuf| {
        if p.is_file() && seen.insert(std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone())) {
            found.push(p);
        }
    };
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path).filter(|d| d.is_absolute()) {
            add(dir.join(exe));
        }
    }
    let usual: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files\Git\cmd\git.exe", r"C:\Program Files (x86)\Git\cmd\git.exe"]
    } else {
        &[
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/usr/bin/git",
            "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
            "/Library/Developer/CommandLineTools/usr/bin/git",
        ]
    };
    for p in usual {
        add(PathBuf::from(p));
    }
    found
}

/// What `git --version` of the executable at `path` says, after "git version": "2.54.0 (Apple
/// Git-157)".
pub fn version_of(path: &Path) -> Option<String> {
    let mut cmd = Command::new(path);
    cmd.arg("--version").stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Some(text.strip_prefix("git version ").unwrap_or(&text).to_owned())
}

/// A value of the user's global git configuration (`~/.gitconfig`); `None` when not set.
pub fn global_config(key: &str) -> Option<String> {
    get_config(&["--global"], key)
}

/// Sets a value of the global git configuration; `None` or an empty value removes it.
pub fn set_global_config(key: &str, value: Option<&str>) -> Result<()> {
    set_config(&["--global"], key, value)
}

/// `scope`: which configuration file, as `git config` takes it (`--global`, `--file <path>`).
fn get_config(scope: &[&str], key: &str) -> Option<String> {
    let args = ["config"].iter().chain(scope).chain(&["--get", key]).copied().collect::<Vec<_>>();
    run(None, args).ok().map(|v| v.trim_end_matches(['\n', '\r']).to_owned())
}

fn set_config(scope: &[&str], key: &str, value: Option<&str>) -> Result<()> {
    let config = |rest: &[&str]| run(None, ["config"].iter().chain(scope).chain(rest).copied().collect::<Vec<_>>());
    match value.filter(|v| !v.is_empty()) {
        Some(v) => config(&[key, v]).map(drop),
        None => match config(&["--unset", key]) {
            Ok(_) => Ok(()),
            // Not set: nothing to remove.
            Err(_) if get_config(scope, key).is_none() => Ok(()),
            Err(e) => Err(e),
        },
    }
}

/// Searches the absolute entries of `path_var` for `name`; on Windows also `name` plus each
/// PATHEXT extension (`git` → `git.exe`).
pub fn find_on_path(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    let exts: Vec<String> = if cfg!(windows) && Path::new(name).extension().is_none() {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| e.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(path_var)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| exts.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .find(|candidate| candidate.is_file())
}

/// The variables HimekoGit sets for git (here and in [`crate::askpass`]), as `WSLENV` passes them
/// into a WSL distribution: `/p` translates a Windows path, `/u` passes the value as it is.
const WSLENV_VARS: &str = "LC_ALL/u:GIT_TERMINAL_PROMPT/u:GIT_EDITOR/u:GIT_OPTIONAL_LOCKS/u:\
                           GIT_ASKPASS/p:SSH_ASKPASS/p:SSH_ASKPASS_REQUIRE/u:HIMEKO_ASKPASS/u";

/// HimekoGit's environment for git: English messages (they are parsed), no prompts on the
/// terminal, no editor. Reads such as `git status` must not refresh the index on the side: the
/// app watches `.git` and would take its own reads for outside changes.
pub(crate) const GIT_ENV: [(&str, &str); 4] =
    [("LC_ALL", "C"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_EDITOR", "true"), ("GIT_OPTIONAL_LOCKS", "0")];

/// A `git` command with HimekoGit's environment: English messages (they are parsed), no prompts on
/// the terminal, no console window on Windows.
///
/// On Windows, a `work_dir` inside a WSL distribution runs the distribution's own git there
/// (see [`crate::wsl`]); paths it prints are the distribution's, turned back with
/// [`crate::wsl::host_path`].
pub fn command<I, S>(work_dir: Option<&Path>, args: I) -> Result<Command>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let wsl = work_dir.and_then(crate::wsl::routed);
    let mut cmd = match &wsl {
        Some(w) => {
            let mut cmd = crate::wsl::wsl_exe();
            cmd.args(["-d", &w.distro, "--cd", &w.linux, "--exec", "git"]);
            let wslenv = match std::env::var("WSLENV").ok().filter(|v| !v.is_empty()) {
                Some(v) => format!("{v}:{WSLENV_VARS}"),
                None => WSLENV_VARS.to_owned(),
            };
            cmd.env("WSLENV", wslenv);
            cmd
        }
        None => {
            let mut cmd = Command::new(git_path().context("Cannot find git on PATH")?);
            if let Some(path) = child_path() {
                cmd.env("PATH", path);
            }
            cmd
        }
    };
    cmd.args(args).envs(GIT_ENV);
    // wsl.exe gets the folder as `--cd`; its own working folder over 9P would only slow it down.
    if let Some(dir) = work_dir.filter(|_| wsl.is_none()) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

/// Folders of programs git starts (gpg to sign, hooks such as pre-commit, git-lfs) that an app
/// opened from the Finder or the Dock does not have on its PATH, unlike a terminal.
#[cfg(not(windows))]
const USUAL_BIN_DIRS: &[&str] =
    &["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/local/MacGPG2/bin"];

/// The PATH git runs with: the app's own, then each usual folder it lacks that exists. `None`
/// when nothing is missing (git then inherits the app's PATH as it is).
fn child_path() -> Option<&'static std::ffi::OsString> {
    static PATH: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
    PATH.get_or_init(|| {
        #[cfg(windows)]
        return None;
        #[cfg(not(windows))]
        {
            let current = std::env::var_os("PATH").unwrap_or_default();
            extended_path(&current, USUAL_BIN_DIRS.iter().map(Path::new).filter(|d| d.is_dir()))
        }
    })
    .as_ref()
}

/// `path_var` followed by those of `extra` it does not already have; `None` when it has them all.
#[cfg_attr(windows, allow(dead_code))]
fn extended_path<'a>(path_var: &OsStr, extra: impl Iterator<Item = &'a Path>) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path_var).collect();
    let before = dirs.len();
    for dir in extra {
        if !dirs.iter().any(|d| d == dir) {
            dirs.push(dir.to_path_buf());
        }
    }
    if dirs.len() == before {
        return None;
    }
    std::env::join_paths(dirs).ok()
}

/// What a thread of [`std::thread::scope`] that ran git returned; its panic as an error.
pub fn joined<T>(handle: std::thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle.join().unwrap_or_else(|_| bail!("Reading the repository failed"))
}

/// Runs git and returns stdout; a non-zero exit becomes an error carrying git's stderr.
pub fn run<I, S>(work_dir: Option<&Path>, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(String::from_utf8_lossy(&run_bytes(work_dir, args)?).into_owned())
}

/// Like [`run`], returning stdout as the bytes git wrote (file contents in a diff need not be
/// UTF-8).
pub fn run_bytes<I, S>(work_dir: Option<&Path>, args: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<std::ffi::OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    // Inside WSL: through a shell kept running there, which spares starting wsl.exe each time.
    if let Some(wsl) = work_dir.and_then(crate::wsl::routed)
        && let Some(done) = crate::wsl::run_in_shell(&wsl, &args, None)
    {
        let (code, stdout, stderr) = done?;
        if code != 0 {
            bail!("{}", crate::wsl::explain(work_dir, &String::from_utf8_lossy(&stderr)));
        }
        return Ok(stdout);
    }
    let Output { status, stdout, stderr } = command(work_dir, &args)?.output().context("Cannot start git")?;
    if !status.success() {
        bail!("{}", crate::wsl::explain(work_dir, &String::from_utf8_lossy(&stderr)));
    }
    Ok(stdout)
}

/// Like [`run`], writing `input` to git's stdin (a patch for `git apply`, say).
pub fn run_with_input<I, S>(work_dir: Option<&Path>, args: I, input: &[u8]) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    use std::io::Write as _;
    let args: Vec<std::ffi::OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    if let Some(wsl) = work_dir.and_then(crate::wsl::routed)
        && let Some(done) = crate::wsl::run_in_shell(&wsl, &args, Some(input))
    {
        let (code, stdout, stderr) = done?;
        if code != 0 {
            bail!("{}", crate::wsl::explain(work_dir, &String::from_utf8_lossy(&stderr)));
        }
        return Ok(String::from_utf8_lossy(&stdout).into_owned());
    }
    let mut child = command(work_dir, &args)?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Cannot start git")?;
    // Written from a thread: git may fill its output pipes before reading all of its input.
    let mut stdin = child.stdin.take().context("No stdin for git")?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let Output { status, stdout, stderr } = child.wait_with_output().context("git failed")?;
    let _ = writer.join();
    if !status.success() {
        bail!("{}", crate::wsl::explain(work_dir, &String::from_utf8_lossy(&stderr)));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Stops a [`run_cancellable`] git from another thread; also says whether git may ask the user
/// questions (a password, say) through the app.
#[derive(Clone, Debug, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    prompts: bool,
}

impl Cancel {
    /// For a command the user started: git and ssh may ask for a password, a passphrase or
    /// whether to trust a host, answered in the app (see [`crate::askpass`]). Without this (an
    /// automatic fetch, say) such a question fails the command instead.
    pub fn with_prompts() -> Self {
        Self { prompts: true, ..Self::default() }
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }
}

/// Message of the error a cancelled [`run_cancellable`] returns.
pub const CANCELLED: &str = "Cancelled";

/// What a git run printed.
pub struct Printed {
    pub stdout: String,
    pub stderr: String,
}

/// Like [`run`] for commands that may take long or wait on the network: git gets no stdin (so a
/// prompt on it fails instead of waiting forever; questions go through the app when `cancel`
/// allows prompts), and `cancel` kills it.
pub fn run_cancellable<I, S>(work_dir: Option<&Path>, args: I, cancel: &Cancel) -> Result<Printed>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if cancel.is_cancelled() {
        bail!(CANCELLED);
    }
    let mut cmd = command(work_dir, args)?;
    // Answers git's and ssh's questions while git runs; stops when this returns.
    let _askpass = if cancel.prompts { crate::askpass::Server::start(&mut cmd) } else { None };
    // Its own process group on Unix, so cancelling reaches the git processes it starts too.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child =
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("Cannot start git")?;
    // Read both pipes on their own threads, so a full pipe never blocks git.
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let status = loop {
        if let Some(status) = child.try_wait().context("Cannot wait for git")? {
            break status;
        }
        if cancel.is_cancelled() {
            kill_tree(&mut child);
            let _ = child.wait();
            bail!(CANCELLED);
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let printed = Printed { stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() };
    if !status.success() {
        bail!("{}", crate::wsl::explain(work_dir, &printed.stderr));
    }
    Ok(printed)
}

/// Stops `child` and the processes it started: `git fetch --all` runs a `git fetch` per remote,
/// and each of those a transport helper such as `git-remote-https`.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let killed = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success());
        if killed {
            return;
        }
    }
    #[cfg(unix)]
    {
        // The whole group: git was started as its leader.
        let group = format!("-{}", child.id());
        if Command::new("kill").args(["-KILL", "--", &group]).status().is_ok_and(|s| s.success()) {
            return;
        }
    }
    let _ = child.kill();
}

/// `git version`, parsed.
pub fn version() -> Result<(u32, u32, u32)> {
    let out = run(None, ["version"])?;
    parse_version(&out).with_context(|| format!("Unexpected `git version` output: {}", out.trim()))
}

/// The numbers after "version"; vendor suffixes such as ".windows.1" or " (Apple Git-…)" are ignored.
pub fn parse_version(output: &str) -> Option<(u32, u32, u32)> {
    let rest = output.trim().split_once("version")?.1.trim();
    let mut parts = rest.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installations_include_the_default_git() {
        let found = installations();
        if let Some(default) = default_git_path() {
            assert!(found.iter().any(|p| p == default), "{found:?}");
        }
        for p in &found {
            assert!(version_of(p).is_some(), "{p:?}");
        }
        eprintln!("{:#?}", found.iter().map(|p| (p, version_of(p))).collect::<Vec<_>>());
    }

    #[test]
    fn sets_and_unsets_config() {
        // A file of its own, as `--global` would use ~/.gitconfig.
        let file = std::env::temp_dir().join(format!("himeko-gitconfig-{}", std::process::id()));
        let path = file.to_string_lossy().into_owned();
        let scope = ["--file", path.as_str()];
        assert_eq!(get_config(&scope, "core.autocrlf"), None);
        set_config(&scope, "core.autocrlf", Some("input")).unwrap();
        assert_eq!(get_config(&scope, "core.autocrlf").as_deref(), Some("input"));
        set_config(&scope, "user.name", Some("Himeko Test")).unwrap();
        assert_eq!(get_config(&scope, "user.name").as_deref(), Some("Himeko Test"));
        set_config(&scope, "core.autocrlf", None).unwrap();
        assert_eq!(get_config(&scope, "core.autocrlf"), None);
        // Removing what is not set is fine.
        set_config(&scope, "core.autocrlf", None).unwrap();
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("git version 2.55.0.windows.3\n"), Some((2, 55, 0)));
        assert_eq!(parse_version("git version 2.39.5 (Apple Git-154)"), Some((2, 39, 5)));
        assert_eq!(parse_version("git version 2.43"), Some((2, 43, 0)));
        assert_eq!(parse_version("not git"), None);
    }

    #[test]
    fn cancelled_before_start() {
        let cancel = Cancel::default();
        cancel.cancel();
        let err = run_cancellable(None, ["version"], &cancel).err().unwrap();
        assert_eq!(err.to_string(), CANCELLED);
        assert!(run_cancellable(None, ["version"], &Cancel::default()).unwrap().stdout.contains("git version"));
    }

    #[test]
    fn wslenv_passes_the_askpass_variable() {
        assert!(WSLENV_VARS.split(':').any(|v| v == format!("{}/u", crate::askpass::ENV)));
    }

    #[test]
    fn extends_path_with_missing_folders_only() {
        let have = std::env::join_paths(["/usr/bin", "/opt/homebrew/bin"]).unwrap();
        let extra = [Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")];
        let got = extended_path(&have, extra.into_iter()).unwrap();
        let dirs: Vec<PathBuf> = std::env::split_paths(&got).collect();
        assert_eq!(dirs, [PathBuf::from("/usr/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
        assert_eq!(extended_path(&have, [Path::new("/usr/bin")].into_iter()), None);
    }

    #[test]
    fn ignores_relative_path_entries() {
        let joined = std::env::join_paths(["relative", "."]).unwrap();
        assert_eq!(find_on_path("git", Some(&joined)), None);
    }
}
