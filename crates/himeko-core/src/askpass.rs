//! Questions git and ssh ask while talking to a remote (a password, a key's passphrase, whether to
//! trust a host) answered in the app's window, as there is no terminal to ask on.
//!
//! A network command started with prompts allowed (see [`crate::git::Cancel::with_prompts`])
//! gets `GIT_ASKPASS` and `SSH_ASKPASS` naming the app's own program, and `HIMEKO_ASKPASS` naming
//! a socket on 127.0.0.1 with a secret token. Git or ssh starts that program with the question;
//! the program, in [`client_main`], sends it over the socket and prints the answer it gets back.
//! On the app's side a [`Server`] hands each question to the handler the UI [`install`]ed.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The variable that tells the program it runs as an askpass helper: `<port> <token>`.
pub const ENV: &str = "HIMEKO_ASKPASS";

/// One question from git or ssh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// As git or ssh wrote it; may span lines (ssh's question about an unknown host does).
    pub prompt: String,
    pub kind: Kind,
}

/// How a question is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A password or passphrase: typed hidden.
    Secret,
    /// A user name: typed in the clear.
    Text,
    /// Yes or no (ssh: continue connecting to a host it does not know?). Answered "yes" or "no".
    Confirm,
}

impl Question {
    pub fn new(prompt: &str) -> Self {
        let prompt = prompt.trim().to_owned();
        let lower = prompt.to_lowercase();
        let kind = if lower.contains("(yes/no") {
            Kind::Confirm
        } else if lower.starts_with("username") {
            Kind::Text
        } else {
            Kind::Secret
        };
        Self { prompt, kind }
    }
}

/// Answers a question, or `None` when the user declines; called on a background thread, and may
/// block until the user has answered.
type Handler = Arc<dyn Fn(Question) -> Option<String> + Send + Sync>;

struct Installed {
    program: PathBuf,
    handler: Handler,
}

fn installed() -> &'static Mutex<Option<Installed>> {
    static INSTALLED: OnceLock<Mutex<Option<Installed>>> = OnceLock::new();
    INSTALLED.get_or_init(|| Mutex::new(None))
}

/// Makes `program` (the app itself, which calls [`client_main`] first thing) the askpass helper
/// of network commands that allow prompts, and `handler` the one that answers.
pub fn install(program: PathBuf, handler: impl Fn(Question) -> Option<String> + Send + Sync + 'static) {
    if let Ok(mut slot) = installed().lock() {
        *slot = Some(Installed { program, handler: Arc::new(handler) });
    }
}

/// Run first in `main`: when the program was started as an askpass helper, asks the app and
/// returns the exit code (0 with the answer printed, 1 when declined or the app is gone).
pub fn client_main() -> Option<i32> {
    let spec = std::env::var(ENV).ok()?;
    // Git and ssh pass the question as the one argument.
    let prompt = std::env::args().nth(1).unwrap_or_default();
    Some(match ask(&spec, &prompt) {
        Ok(Some(answer)) => {
            println!("{answer}");
            0
        }
        _ => 1,
    })
}

/// Sends `prompt` to the app named by `spec` (`<port> <token>`) and waits for the answer.
fn ask(spec: &str, prompt: &str) -> io::Result<Option<String>> {
    let (port, token) = spec.split_once(' ').ok_or_else(|| io::Error::other("bad HIMEKO_ASKPASS"))?;
    let port: u16 = port.parse().map_err(io::Error::other)?;
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    write!(stream, "{token}\n{}\n", escape(prompt))?;
    let mut reader = BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status)?;
    if status.trim_end() != "ok" {
        return Ok(None);
    }
    let mut answer = String::new();
    reader.read_line(&mut answer)?;
    Ok(Some(answer.trim_end_matches(['\r', '\n']).to_owned()))
}

/// Answers askpass questions for one git command, while it lives.
pub(crate) struct Server {
    stop: Arc<AtomicBool>,
}

impl Server {
    /// Listens, and points `cmd`'s askpass variables at it; `None` (and `cmd` left as it is)
    /// when no handler is installed or no socket can be opened.
    pub(crate) fn start(cmd: &mut Command) -> Option<Self> {
        let (program, handler) = {
            let slot = installed().lock().ok()?;
            let it = slot.as_ref()?;
            (it.program.clone(), it.handler.clone())
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        listener.set_nonblocking(true).ok()?;
        let port = listener.local_addr().ok()?.port();
        let token = token();
        cmd.env("GIT_ASKPASS", &program)
            .env("SSH_ASKPASS", &program)
            // ssh uses SSH_ASKPASS without a terminal only when told to (OpenSSH 8.4 and later).
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(ENV, format!("{port} {token}"));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    // One question at a time: git asks them in turn.
                    Ok((stream, _)) => {
                        let _ = answer(stream, &token, &handler);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                    Err(_) => break,
                }
            }
        });
        Some(Self { stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Reads one question from `stream` and writes back the handler's answer. A connection without
/// the token (another program on this machine) is dropped unanswered.
fn answer(stream: TcpStream, token: &str, handler: &Handler) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    if line.trim_end() != token {
        return Ok(());
    }
    line.clear();
    reader.read_line(&mut line)?;
    let question = Question::new(&unescape(line.trim_end_matches(['\r', '\n'])));
    let mut stream = stream;
    match handler(question) {
        Some(answer) => write!(stream, "ok\n{}\n", answer.replace(['\r', '\n'], "")),
        None => stream.write_all(b"no\n"),
    }
}

/// 128 unpredictable bits: std's hash keys are seeded from the system's randomness.
fn token() -> String {
    (0..2u64)
        .map(|i| {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(i);
            format!("{:016x}", hasher.finish())
        })
        .collect()
}

/// A prompt on one line: `\` and line breaks escaped.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => match chars.next() {
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            (c, false) => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_of_questions() {
        assert_eq!(Question::new("Username for 'https://example.com': ").kind, Kind::Text);
        assert_eq!(Question::new("Password for 'https://me@example.com': ").kind, Kind::Secret);
        assert_eq!(Question::new("Enter passphrase for key '/home/me/.ssh/id_ed25519': ").kind, Kind::Secret);
        let host = "The authenticity of host 'h' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(Question::new(host).kind, Kind::Confirm);
    }

    #[test]
    fn escapes_round_trip() {
        for text in ["plain", "two\nlines", "back\\slash\\n not a break", "end\\"] {
            assert_eq!(unescape(&escape(text)), text);
        }
    }

    /// The whole trip: a command started with the server gets the variables, a helper started
    /// with them gets the handler's answer, and one without the token gets nothing.
    #[test]
    fn asks_the_handler() {
        install(PathBuf::from("/askpass"), |q: Question| match q.kind {
            Kind::Confirm => Some("yes".into()),
            Kind::Text => None,
            Kind::Secret => Some(format!("secret for {}", q.prompt.lines().count())),
        });
        let mut cmd = Command::new("true");
        let _server = Server::start(&mut cmd).unwrap();
        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        assert_eq!(envs["GIT_ASKPASS"].as_deref(), Some("/askpass"));
        assert_eq!(envs["SSH_ASKPASS_REQUIRE"].as_deref(), Some("force"));
        let spec = envs[ENV].clone().unwrap();

        assert_eq!(ask(&spec, "Password for 'https://x':").unwrap().as_deref(), Some("secret for 1"));
        assert_eq!(ask(&spec, "one\ntwo (yes/no)?").unwrap().as_deref(), Some("yes"));
        assert_eq!(ask(&spec, "Username for 'https://x':").unwrap(), None);
        let port = spec.split_once(' ').unwrap().0;
        assert_eq!(ask(&format!("{port} wrong-token"), "Password:").ok().flatten(), None);
        if let Ok(mut slot) = installed().lock() {
            *slot = None;
        }
    }
}
