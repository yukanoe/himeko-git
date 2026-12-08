//! Repositories inside a WSL distribution (`\\wsl.localhost\<distro>\...`, `\\wsl$\<distro>\...`).
//!
//! Windows reaches those files through the 9P file server of the distribution's virtual machine,
//! where every file lookup is a round trip: `git status` on a few hundred files takes about a
//! second there, against milliseconds for the distribution's own git reading its own disk. So git
//! runs inside the distribution for such a repository (`wsl.exe --exec git ...`), and the paths it
//! prints are turned back into ones Windows can open.
//!
//! Starting `wsl.exe` costs about 120 ms each time, far more than the git commands themselves, so
//! the plain ones ([`crate::git::run`]) go to a few shells kept running in the distribution
//! ([`run_in_shell`]); the others (a pipe to stdin, cancelling, streaming) start their own.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

/// A path of a WSL distribution's file system, as seen from Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslPath {
    /// `wsl.localhost` or `wsl$`, as written, so paths made from it match the ones the user opened.
    pub host: String,
    pub distro: String,
    /// The same place inside the distribution: `/home/me/src`.
    pub linux: String,
}

impl WslPath {
    /// `path` as a WSL path; `None` for any other path (a drive, another share).
    pub fn parse(path: &Path) -> Option<Self> {
        let s = path.to_str()?;
        let rest = [r"\\?\UNC\", r"\\", "//"].iter().find_map(|p| s.strip_prefix(p))?;
        let mut parts = rest.splitn(3, ['\\', '/']);
        let host = parts.next()?;
        if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
            return None;
        }
        let distro = parts.next().filter(|d| !d.is_empty())?;
        let inner = parts.next().unwrap_or("").replace('\\', "/");
        let inner = inner.trim_matches('/');
        let linux = if inner.is_empty() { "/".to_owned() } else { format!("/{inner}") };
        Some(Self { host: host.to_owned(), distro: distro.to_owned(), linux })
    }

    /// A path printed by git inside this distribution, as Windows reaches it: `/home/me` →
    /// `\\wsl.localhost\<distro>\home\me`, and a Windows drive mounted at `/mnt/c/x` → `C:\x`. A
    /// relative path (to the folder git ran in) is left as it is.
    pub fn to_windows(&self, linux: &str) -> PathBuf {
        if !linux.starts_with('/') {
            return PathBuf::from(linux);
        }
        if let Some(rest) = linux.strip_prefix("/mnt/") {
            let mut it = rest.splitn(2, '/');
            let drive = it.next().unwrap_or("");
            if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
                let tail = it.next().unwrap_or("").replace('/', "\\");
                return PathBuf::from(format!("{}:\\{tail}", drive.to_ascii_uppercase()));
            }
        }
        let tail = linux.trim_start_matches('/').replace('/', "\\");
        PathBuf::from(format!(r"\\{}\{}\{tail}", self.host, self.distro))
    }
}

/// A path git printed while running in `work_dir`, as this program can open it: unchanged unless
/// git ran inside a WSL distribution (see [`crate::git::command`]).
pub fn host_path(work_dir: &Path, printed: &str) -> PathBuf {
    match routed(work_dir) {
        Some(wsl) => wsl.to_windows(printed),
        None => PathBuf::from(printed),
    }
}

/// Repositories in WSL run Windows' git (over 9P) instead of the distribution's: Settings ›
/// Git › Repositories in WSL.
static IN_WINDOWS: AtomicBool = AtomicBool::new(false);

/// Runs git for repositories in WSL with Windows' git (`true`) or the distribution's (`false`,
/// the default).
pub fn set_in_windows(on: bool) {
    IN_WINDOWS.store(on, Ordering::Relaxed);
}

/// The WSL distribution git runs in for `work_dir`, if it runs in one: on Windows, unless
/// [`set_in_windows`] chose Windows' git.
pub(crate) fn routed(work_dir: &Path) -> Option<WslPath> {
    if !cfg!(windows) || IN_WINDOWS.load(Ordering::Relaxed) {
        return None;
    }
    WslPath::parse(work_dir)
}

/// git's error for a command run in `work_dir`, with what to do about it where git's own words
/// would leave someone at a loss: a sign-in that failed inside WSL (agents and the WSL terminal
/// sign in the same way), git in WSL older than HimekoGit needs, or Windows' git refusing a folder
/// it does not own.
pub(crate) fn explain(work_dir: Option<&Path>, stderr: &str) -> String {
    let stderr = stderr.trim();
    let Some(dir) = work_dir else { return stderr.to_owned() };
    if let Some(wsl) = routed(dir) {
        let distro = &wsl.distro;
        if !is_sign_in_failure(stderr) {
            return match git_version(dir, distro) {
                Some((major, minor, patch)) if (major, minor) < crate::git::MINIMUM_VERSION => {
                    let (min_major, min_minor) = crate::git::MINIMUM_VERSION;
                    format!(
                        "{stderr}\n\ngit in WSL ({distro}) is {major}.{minor}.{patch}, too old: HimekoGit needs \
                         {min_major}.{min_minor} or newer. Update it there, or choose Settings › Git › Repositories \
                         in WSL › In Windows."
                    )
                }
                _ => stderr.to_owned(),
            };
        }
        if stderr.contains("Permission denied (publickey") {
            return format!(
                "{stderr}\n\nssh in WSL ({distro}) has no key this server accepts: add one in the distribution's ~/.ssh \
                 (agents and the WSL terminal use the same), or choose Settings › Git › Repositories in WSL › In Windows."
            );
        }
        let url = failed_url(stderr);
        let helper = url.as_deref().and_then(|u| {
            crate::git::run(Some(dir), ["config", "--get-urlmatch", "credential.helper", u])
                .ok()
                .map(|h| h.trim().to_owned())
                .filter(|h| !h.is_empty())
        });
        let host = url.as_deref().map(host_of).unwrap_or("the server");
        let how = match helper {
            Some(h) => format!("with its credential helper `{h}`: sign in again there"),
            None => "and has no credential helper for it: set one up there".to_owned(),
        };
        return format!(
            "{stderr}\n\ngit in WSL ({distro}) could not sign in to {host} {how} (agents and the WSL terminal use the \
             same), or choose Settings › Git › Repositories in WSL › In Windows to use Windows' credentials."
        );
    }
    if WslPath::parse(dir).is_some() && stderr.contains("dubious ownership") {
        return format!("{stderr}\n\nOr choose Settings › Git › Repositories in WSL › In WSL 2.");
    }
    stderr.to_owned()
}

/// The version of `distro`'s git, asked once per distribution (and `None` while asking, so a
/// failure to ask does not ask again).
fn git_version(dir: &Path, distro: &str) -> Option<(u32, u32, u32)> {
    static ASKED: LazyLock<Mutex<HashMap<String, Option<(u32, u32, u32)>>>> = LazyLock::new(Mutex::default);
    {
        let mut asked = ASKED.lock().ok()?;
        if let Some(&known) = asked.get(distro) {
            return known;
        }
        asked.insert(distro.to_owned(), None);
    }
    let version = crate::git::run(Some(dir), ["version"]).ok().and_then(|out| crate::git::parse_version(&out));
    ASKED.lock().ok()?.insert(distro.to_owned(), version);
    version
}

/// git or ssh could not sign in (not: the network is down, the repository does not exist).
fn is_sign_in_failure(stderr: &str) -> bool {
    [
        "Authentication failed",
        "Access denied",
        "could not read Username",
        "could not read Password",
        "terminal prompts disabled",
        "Permission denied (publickey",
        "Invalid username or password",
    ]
    .iter()
    .any(|p| stderr.contains(p))
}

/// The URL in "Authentication failed for 'https://host/repo.git/'".
fn failed_url(stderr: &str) -> Option<String> {
    let start = stderr.find("'http")? + 1;
    let len = stderr[start..].find('\'')?;
    Some(stderr[start..start + len].to_owned())
}

/// `https://user@host:443/repo` → `host:443`.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or(rest);
    rest.rsplit_once('@').map_or(rest, |(_, h)| h)
}

/// `wsl.exe`, by its full path: a `wsl.exe` in the repository's folder must not be picked up.
pub(crate) fn wsl_exe() -> Command {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(Path::new(&root).join(r"System32\wsl.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// A `sh` running in a distribution, reading commands from its stdin; each answer is a header
/// line, then git's stdout and stderr.
struct Shell {
    distro: String,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    /// When its last command ended.
    used: Instant,
    /// `base64` is there, to hand git its input (see [`Shell::run`]).
    base64: bool,
}

/// Starts each answer, so that one read out of step is noticed instead of taken for output.
const MARK: &str = "himeko-wsl-git";

/// Shells left idle, for the next commands; more run while commands overlap, and up to this many
/// are kept per distribution: reading a repository runs about ten git commands side by side
/// (`History::load`, `refs::load`), and each shell started anew costs as much as wsl.exe.
const KEEP: usize = 16;

/// A shell idle this long is ended: kept shells hold the distribution's virtual machine up,
/// which WSL would otherwise shut down when nothing runs in it.
const IDLE_FOR: Duration = Duration::from_secs(5 * 60);

static IDLE: Mutex<Vec<Shell>> = Mutex::new(Vec::new());

/// Distributions where no shell could be started (no git there, say), and when: for a minute
/// their commands start git on their own without trying again.
static NO_SHELL: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// How long a distribution without a shell is left before one is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// Ends the shells idle for [`IDLE_FOR`], once a minute, from the first shell kept.
fn reap_idle_shells() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(60));
                // Dropped outside the lock: ending a shell waits for wsl.exe.
                let ended: Vec<Shell> = match IDLE.lock() {
                    Ok(mut idle) => {
                        let (old, kept) =
                            std::mem::take(&mut *idle).into_iter().partition(|s| s.used.elapsed() >= IDLE_FOR);
                        *idle = kept;
                        old
                    }
                    Err(_) => return,
                };
                drop(ended);
            }
        });
    });
}

impl Shell {
    fn start(distro: &str) -> Result<Self> {
        let mut child = wsl_exe()
            .args(["-d", distro, "--exec", "sh", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Cannot start wsl.exe")?;
        let stdin = child.stdin.take().context("No stdin for wsl.exe")?;
        let stdout = BufReader::new(child.stdout.take().context("No stdout for wsl.exe")?);
        let mut shell = Self { distro: distro.to_owned(), child, stdin, stdout, used: Instant::now(), base64: false };
        // git's output goes to files first, so that its length can lead the answer.
        let setup = format!(
            "o=$(mktemp) && e=$(mktemp) && i=$(mktemp) && trap 'rm -f \"$o\" \"$e\" \"$i\"' EXIT && command -v git >/dev/null \
             && echo {MARK} $(command -v base64 >/dev/null && echo base64)\n"
        );
        shell.stdin.write_all(setup.as_bytes())?;
        shell.stdin.flush()?;
        let mut line = String::new();
        shell.stdout.read_line(&mut line)?;
        let mut words = line.split_whitespace();
        if words.next() != Some(MARK) {
            bail!("No git in WSL distribution {distro}");
        }
        shell.base64 = words.next() == Some("base64");
        Ok(shell)
    }

    /// Runs git in `dir` with `args`, `input` on its stdin: its exit code, stdout and stderr. The
    /// input goes in the command line, in base64, and through a file to git: written straight to
    /// the shell's stdin it could be read by the shell as commands.
    fn run(&mut self, dir: &str, args: &[OsString], input: Option<&[u8]>) -> Result<(i32, Vec<u8>, Vec<u8>)> {
        // All in one group whose output goes to the files, so that a failed decoding leaves no
        // output of an earlier command there.
        let mut line = String::from("{ ");
        let stdin = match input {
            Some(bytes) => {
                line.push_str(&format!("printf %s '{}' | base64 -d >\"$i\" && ", base64(bytes)));
                "\"$i\""
            }
            None => "/dev/null",
        };
        line.push_str(&format!("(cd {} && exec env", quote(dir)));
        for (k, v) in crate::git::GIT_ENV {
            line.push_str(&format!(" {k}={}", quote(v)));
        }
        line.push_str(" git");
        for a in args {
            line.push(' ');
            line.push_str(&quote(&a.to_string_lossy()));
        }
        // `printf` gets `\n` as two characters, and writes the line break itself.
        line.push_str(&format!(
            ") <{stdin}; }} >\"$o\" 2>\"$e\"; c=$?; printf '{MARK} %d %d %d\\n' \"$c\" \"$(wc -c <\"$o\")\" \"$(wc -c <\"$e\")\"; cat \"$o\" \"$e\"\n"
        ));
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.flush()?;
        let mut header = String::new();
        self.stdout.read_line(&mut header)?;
        let mut f = header.split_whitespace();
        if f.next() != Some(MARK) {
            bail!("Unexpected answer from the WSL shell: {header:?}");
        }
        let mut num = || f.next().and_then(|n| n.parse::<usize>().ok()).context("Unexpected answer from the WSL shell");
        let (code, out_len, err_len) = (num()?, num()?, num()?);
        let mut out = vec![0; out_len];
        self.stdout.read_exact(&mut out)?;
        let mut err = vec![0; err_len];
        self.stdout.read_exact(&mut err)?;
        Ok((code as i32, out, err))
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `bytes` in base64 (RFC 4648, padded), as `base64 -d` reads it.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n =
            (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `s` as one word for `sh`.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Runs git with `args` (and `input` on its stdin) in `wsl`'s folder through a shell kept running
/// in its distribution: the exit code, stdout and stderr. `None` when no shell can be had (no git
/// there, say; no `base64` for an input): then start git on its own.
pub(crate) fn run_in_shell(
    wsl: &WslPath,
    args: &[OsString],
    input: Option<&[u8]>,
) -> Option<Result<(i32, Vec<u8>, Vec<u8>)>> {
    let idle = IDLE.lock().ok().and_then(|mut idle| {
        let at = idle.iter().rposition(|s| s.distro == wsl.distro)?;
        Some(idle.swap_remove(at))
    });
    let mut shell = match idle {
        Some(shell) => shell,
        None => {
            let failed_lately = NO_SHELL.lock().is_ok_and(|mut no| {
                no.retain(|(_, at)| at.elapsed() < RETRY_AFTER);
                no.iter().any(|(d, _)| *d == wsl.distro)
            });
            if failed_lately {
                return None;
            }
            match Shell::start(&wsl.distro) {
                Ok(shell) => shell,
                Err(_) => {
                    if let Ok(mut no) = NO_SHELL.lock() {
                        no.push((wsl.distro.clone(), Instant::now()));
                    }
                    return None;
                }
            }
        }
    };
    if input.is_some() && !shell.base64 {
        put_back(shell);
        return None;
    }
    let result = shell.run(&wsl.linux, args, input);
    shell.used = Instant::now();
    // A shell that failed is in an unknown state (or gone, the distribution shut down): dropped.
    if result.is_ok() {
        put_back(shell);
    }
    Some(result)
}

/// Keeps `shell` for the next commands, unless enough are kept already.
fn put_back(shell: Shell) {
    if let Ok(mut idle) = IDLE.lock()
        && idle.iter().filter(|s| s.distro == shell.distro).count() < KEEP
    {
        idle.push(shell);
        reap_idle_shells();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wsl_paths() {
        let p = WslPath::parse(Path::new(r"\\wsl.localhost\Ubuntu\home\me\src\")).unwrap();
        assert_eq!((p.host.as_str(), p.distro.as_str(), p.linux.as_str()), ("wsl.localhost", "Ubuntu", "/home/me/src"));
        let p = WslPath::parse(Path::new(r"\\wsl$\AlmaLinux-10")).unwrap();
        assert_eq!((p.host.as_str(), p.distro.as_str(), p.linux.as_str()), ("wsl$", "AlmaLinux-10", "/"));
        let p = WslPath::parse(Path::new(r"\\?\UNC\WSL.LOCALHOST\Debian\tmp")).unwrap();
        assert_eq!((p.distro.as_str(), p.linux.as_str()), ("Debian", "/tmp"));
        let p = WslPath::parse(Path::new("//wsl.localhost/Ubuntu/home/me")).unwrap();
        assert_eq!(p.linux, "/home/me");
        assert_eq!(WslPath::parse(Path::new(r"\\server\share\x")), None);
        assert_eq!(WslPath::parse(Path::new(r"D:\workspace")), None);
        assert_eq!(WslPath::parse(Path::new(r"\\wsl.localhost\")), None);
    }

    /// Opens the WSL repository `HIMEKO_WSL_REPO` names (`\\wsl.localhost\<distro>\...`) through
    /// the distribution's git; skipped without it.
    #[test]
    fn reads_a_repository_in_wsl() {
        let Some(dir) = std::env::var_os("HIMEKO_WSL_REPO").map(PathBuf::from) else { return };
        let started = std::time::Instant::now();
        let repo = crate::repo::Repository::open(&dir).unwrap();
        assert!(WslPath::parse(&repo.root).is_some(), "{:?}", repo.root);
        let dirs = repo.git_dirs().unwrap();
        assert!(dirs.iter().all(|d| d.is_dir()), "{dirs:?}");
        let status = std::time::Instant::now();
        crate::worktree::status(&repo).unwrap();
        let status = status.elapsed();
        let refs = crate::refs::load(&repo).unwrap();
        crate::merge::state(&repo).unwrap();
        crate::rebase::state(&repo).unwrap();
        let printed = crate::git::run(Some(&repo.root), ["log", "-1", "--format=%s%x1f%H", "HEAD"]).unwrap();
        assert!(printed.contains('\u{1f}'), "{printed:?}");
        // Through the kept shell and through a wsl.exe of its own: the same bytes, whatever the
        // arguments hold, and git's failures reported the same.
        let direct = |args: &[&str]| crate::git::command(Some(&repo.root), args).unwrap().output().unwrap();
        for args in [
            &["rev-parse", "--sq-quote", "it's", "two\nlines", "$HOME", "`x`", "a\\b", ""][..],
            &["log", "--format=%H %P %an%n%B", "HEAD"],
            &["cat-file", "-p", "HEAD:"],
        ] {
            let shell = crate::git::run_bytes(Some(&repo.root), args).unwrap();
            assert_eq!(shell, direct(args).stdout, "{args:?}");
        }
        // Input through the kept shell: every byte value, quotes, line breaks.
        let input: Vec<u8> = (0..=255u8).chain(*b"it's\n$HOME `x`\n").collect();
        let hashed = crate::git::run_with_input(Some(&repo.root), ["hash-object", "--stdin"], &input).unwrap();
        let mut child = crate::git::command(Some(&repo.root), ["hash-object", "--stdin"])
            .unwrap()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        assert_eq!(hashed.as_bytes(), child.wait_with_output().unwrap().stdout);
        let empty = crate::git::run_with_input(Some(&repo.root), ["hash-object", "--stdin"], b"").unwrap();
        assert_eq!(empty.trim(), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
        let err = crate::git::run(Some(&repo.root), ["rev-parse", "--verify", "no-such-ref"]).unwrap_err();
        assert!(err.to_string().contains("Needed a single revision"), "{err}");
        // Many at once, as the app reads a repository.
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| assert!(crate::git::run(Some(&repo.root), ["status", "--porcelain"]).is_ok()));
            }
        });
        let warm = std::time::Instant::now();
        crate::details::load(&repo, "HEAD").unwrap();
        eprintln!("details of HEAD: {:?}", warm.elapsed());
        // What a reload reads, side by side, twice: the second time the shells are all there.
        for round in 1..=2 {
            let started = std::time::Instant::now();
            std::thread::scope(|s| {
                s.spawn(|| crate::refs::load(&repo).unwrap());
                s.spawn(|| crate::worktree::status(&repo).unwrap());
                s.spawn(|| crate::merge::state(&repo).unwrap());
                s.spawn(|| crate::rebase::state(&repo).unwrap());
                s.spawn(|| repo.git_dirs().unwrap());
                s.spawn(|| repo.current_branch());
            });
            eprintln!("parallel reads, round {round}: {:?}", started.elapsed());
        }
        eprintln!("{:?}: {} branches; status {status:?}, all {:?}", repo.root, refs.branches.len(), started.elapsed());
    }

    /// Stages one hunk of a scratch repository made in `/tmp` of the distribution
    /// `HIMEKO_WSL_REPO` lies in: `git apply` gets the patch through the kept shell. Skipped without
    /// that variable.
    #[test]
    fn stages_a_hunk_in_wsl() {
        let Some(wsl) = std::env::var_os("HIMEKO_WSL_REPO").and_then(|p| WslPath::parse(Path::new(&p))) else {
            return;
        };
        let name = format!("himeko-hunk-{}", std::process::id());
        let tmp = wsl.to_windows("/tmp");
        let dir = tmp.join(&name);
        let g = |args: &[&str]| crate::git::run(Some(&dir), args).unwrap();
        crate::git::run(Some(&tmp), ["init", "-q", "-b", "main", &name]).unwrap();
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.invalid"), ("commit.gpgsign", "false")] {
            g(&["config", k, v]);
        }
        let lines: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        std::fs::write(dir.join("a.txt"), lines.join("\n") + "\n").unwrap();
        g(&["add", "a.txt"]);
        g(&["commit", "-q", "-m", "a"]);
        let mut changed = lines.clone();
        changed[1] = "line 2, changed".into();
        changed[35] = "line 36, changed".into();
        std::fs::write(dir.join("a.txt"), changed.join("\n") + "\n").unwrap();
        let repo = crate::repo::Repository::open(&dir).unwrap();
        crate::worktree::apply_hunk(&repo, "a.txt", 1, crate::worktree::HunkAction::Stage).unwrap();
        let staged = g(&["diff", "--cached"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(staged.contains("+line 36, changed") && !staged.contains("+line 2, changed"), "{staged}");
    }

    #[test]
    fn reads_sign_in_failures() {
        let gitlab = "remote: HTTP Basic: Access denied. If a password was provided...\n\
                      fatal: Authentication failed for 'https://git.example.org/me/app.git/'";
        assert!(is_sign_in_failure(gitlab));
        assert_eq!(failed_url(gitlab).as_deref(), Some("https://git.example.org/me/app.git/"));
        assert_eq!(host_of("https://git.example.org/me/app.git/"), "git.example.org");
        assert_eq!(host_of("https://me@git.example.org:8443/x"), "git.example.org:8443");
        assert!(is_sign_in_failure("git@github.com: Permission denied (publickey)."));
        assert!(!is_sign_in_failure("fatal: unable to access 'https://x/': Could not resolve host: x"));
        assert!(!is_sign_in_failure("fatal: repository 'https://x/y/' not found"));
    }

    #[test]
    fn encodes_base64() {
        for (raw, b64) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE=")]
        {
            assert_eq!(base64(raw.as_bytes()), b64);
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn quotes_for_sh() {
        assert_eq!(quote("plain"), "'plain'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn maps_printed_paths_back() {
        let p = WslPath::parse(Path::new(r"\\wsl.localhost\Ubuntu\home\me")).unwrap();
        assert_eq!(p.to_windows("/home/me/repo/.git"), PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\repo\.git"));
        assert_eq!(p.to_windows("/mnt/d/work/repo"), PathBuf::from(r"D:\work\repo"));
        assert_eq!(p.to_windows("/mnt/data/x"), PathBuf::from(r"\\wsl.localhost\Ubuntu\mnt\data\x"));
        assert_eq!(p.to_windows(".git/MERGE_MSG"), PathBuf::from(".git/MERGE_MSG"));
    }
}
