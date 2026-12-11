//! GnuPG, for signing commits: finding the `gpg` git signs with, its secret keys, and making one.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::git;

/// The `gpg` program and the keyring it uses.
#[derive(Clone, Debug)]
pub struct Gpg {
    pub path: PathBuf,
    /// "2.4.7"
    pub version: String,
    /// `GNUPGHOME` for every run; `None`: gpg's own (`~/.gnupg`).
    pub home: Option<PathBuf>,
}

/// A secret key that can sign.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub fingerprint: String,
    /// "Name <email>", its first user id.
    pub user_id: String,
}

/// Where gpg is usually installed when the PATH an app gets does not have it. Only this system's
/// folders: `join_paths` refuses a list with the other system's separator in it (`C:` on Unix).
#[cfg(not(windows))]
const USUAL_PLACES: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/MacGPG2/bin", "/usr/bin"];
#[cfg(windows)]
const USUAL_PLACES: &[&str] =
    &[r"C:\Program Files (x86)\GnuPG\bin", r"C:\Program Files\GnuPG\bin", r"C:\Program Files\Git\usr\bin"];

/// The gpg git signs with: `gpg.program` when set, else `gpg` on PATH or in the usual places.
/// `None` when there is none that runs.
pub fn find() -> Option<Gpg> {
    let configured = git::global_config("gpg.program").filter(|p| !p.trim().is_empty());
    let path = match configured {
        Some(program) => {
            let program = PathBuf::from(program.trim());
            if program.is_absolute() { Some(program) } else { locate(&program.to_string_lossy()) }
        }
        None => locate("gpg").or_else(|| locate("gpg2")),
    }?;
    at(path, None)
}

/// The gpg at `path`, with `home` as its keyring folder (tests use a folder of their own).
pub fn at(path: PathBuf, home: Option<PathBuf>) -> Option<Gpg> {
    let mut gpg = Gpg { path, version: String::new(), home };
    let out = gpg.run(["--version"], None).ok()?;
    gpg.version = out.lines().next()?.rsplit(' ').next()?.to_owned();
    Some(gpg)
}

fn locate(name: &str) -> Option<PathBuf> {
    git::find_on_path(name, std::env::var_os("PATH").as_deref()).or_else(|| {
        let usual = std::env::join_paths(USUAL_PLACES.iter().map(Path::new)).ok()?;
        git::find_on_path(name, Some(&usual))
    })
}

impl Gpg {
    fn command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = Command::new(&self.path);
        cmd.args(args).env("LC_ALL", "C");
        if let Some(home) = &self.home {
            cmd.env("GNUPGHOME", home);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd
    }

    /// Runs gpg, writing `input` to its stdin, and returns stdout.
    fn run<I, S>(&self, args: I, input: Option<&[u8]>) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut child = self
            .command(args)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Cannot start {}", self.path.display()))?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(input).context("Cannot write to gpg")?;
        }
        let Output { status, stdout, stderr } = child.wait_with_output().context("gpg failed")?;
        if !status.success() {
            bail!("{}", String::from_utf8_lossy(&stderr).trim());
        }
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    /// The secret keys that can sign now (not expired, not revoked).
    pub fn signing_keys(&self) -> Result<Vec<Key>> {
        let out = self.run(["--batch", "--list-secret-keys", "--with-colons", "--fixed-list-mode"], None)?;
        Ok(parse_secret_keys(&out))
    }

    /// Makes an Ed25519 key that signs, for `name <email>`, never expiring, protected by
    /// `passphrase` (none when empty); returns its fingerprint.
    pub fn generate(&self, name: &str, email: &str, passphrase: &str) -> Result<String> {
        let (name, email) = (name.trim(), email.trim());
        if name.is_empty() || email.is_empty() {
            bail!("A key needs a name and an email");
        }
        let user_id = format!("{name} <{email}>");
        let out = self.run(
            [
                "--batch",
                "--status-fd",
                "1",
                "--pinentry-mode",
                "loopback",
                "--passphrase-fd",
                "0",
                "--quick-generate-key",
                &user_id,
                "ed25519",
                "sign",
                "never",
            ],
            Some(format!("{passphrase}\n").as_bytes()),
        )?;
        // [GNUPG:] KEY_CREATED P <fingerprint>
        out.lines()
            .find_map(|l| l.strip_prefix("[GNUPG:] KEY_CREATED ")?.split(' ').nth(1).map(str::to_owned))
            .context("gpg made no key")
    }

    /// The public key, armored, to add to GitHub or GitLab.
    pub fn public_key(&self, key: &str) -> Result<String> {
        let out = self.run(["--batch", "--armor", "--export", key], None)?;
        if out.trim().is_empty() {
            bail!("No public key {key}");
        }
        Ok(out)
    }
}

/// The signing keys in `gpg --list-secret-keys --with-colons` output.
fn parse_secret_keys(out: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    // The key being read: can it sign, its fingerprint, its first user id.
    let mut current: Option<(bool, Option<String>, Option<String>)> = None;
    let mut finish = |current: &mut Option<(bool, Option<String>, Option<String>)>| {
        if let Some((true, Some(fingerprint), user_id)) = current.take() {
            keys.push(Key { fingerprint, user_id: user_id.unwrap_or_default() });
        }
    };
    for line in out.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        match fields.first() {
            Some(&"sec") => {
                finish(&mut current);
                let validity = fields.get(1).copied().unwrap_or("");
                // Field 12, upper case: what the key with its subkeys can do.
                let can_sign = fields.get(11).is_some_and(|c| c.contains('S'));
                current = Some((can_sign && !matches!(validity, "r" | "e" | "d" | "i"), None, None));
            }
            Some(&"fpr") => {
                if let Some((_, fpr @ None, _)) = current.as_mut() {
                    *fpr = fields.get(9).map(|f| (*f).to_owned());
                }
            }
            Some(&"uid") => {
                if let Some((_, _, uid @ None, ..)) = current.as_mut() {
                    *uid = fields.get(9).map(|u| unescape(u));
                }
            }
            Some(&"ssb") => {
                // A subkey's fingerprint follows; the primary's is taken already.
            }
            _ => {}
        }
    }
    finish(&mut current);
    keys
}

/// gpg's colon format escapes `:` and the like as `\x3a`.
fn unescape(field: &str) -> String {
    let mut out = String::new();
    let mut rest = field;
    while let Some(at) = rest.find("\\x") {
        out.push_str(&rest[..at]);
        match rest.get(at + 2..at + 4).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte as char);
                rest = &rest[at + 4..];
            }
            None => {
                out.push_str("\\x");
                rest = &rest[at + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_places_make_a_search_path() {
        assert!(std::env::join_paths(USUAL_PLACES.iter().map(Path::new)).is_ok());
    }

    #[test]
    fn parses_secret_keys() {
        let out = "\
sec:u:255:22:AAAA:1700000000:::u:::scESC:::+:::ed25519:::0:
fpr:::::::::FPRAAAA:
grp:::::::::X:
uid:u::::1700000000::H::Ann <ann@example.invalid>::::::::::0:
uid:u::::1700000000::H::Ann Work <ann@work.invalid>::::::::::0:
ssb:u:255:18:BBBB:1700000000::::::e:::+:::cv25519::
fpr:::::::::FPRBBBB:
sec:e:255:22:CCCC:1600000000:1650000000::u:::scESC:::+:::ed25519:::0:
fpr:::::::::FPRCCCC:
uid:e::::1600000000::H::Old <old@example.invalid>::::::::::0:
sec:u:3072:1:DDDD:1700000000:::u:::cE:::+:::::0:
fpr:::::::::FPRDDDD:
uid:u::::1700000000::H::Encrypt only\\x3a no <e@example.invalid>::::::::::0:
";
        assert_eq!(
            parse_secret_keys(out),
            vec![Key { fingerprint: "FPRAAAA".into(), user_id: "Ann <ann@example.invalid>".into() }]
        );
        assert_eq!(unescape("a\\x3ab"), "a:b");
    }

    /// Makes a key in a keyring of its own, when gpg is installed.
    #[test]
    fn generates_a_key() {
        let Some(path) = locate("gpg") else { return };
        // The gpg of MSYS2 or Git for Windows ("Home: /c/…") does not take a Windows GNUPGHOME.
        #[cfg(windows)]
        if Command::new(&path)
            .arg("--version")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with("Home: /")))
        {
            return;
        }
        let home = std::env::temp_dir().join(format!("himeko-gpg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let gpg = at(path, Some(home.clone())).unwrap();
        assert!(gpg.signing_keys().unwrap().is_empty());
        let fingerprint = gpg.generate("Test", "test@example.invalid", "").unwrap();
        let keys = gpg.signing_keys().unwrap();
        assert_eq!(keys, vec![Key { fingerprint: fingerprint.clone(), user_id: "Test <test@example.invalid>".into() }]);
        assert!(gpg.public_key(&fingerprint).unwrap().contains("BEGIN PGP PUBLIC KEY BLOCK"));
        assert!(gpg.generate("", "x@example.invalid", "").is_err());
        let _ = Command::new("gpgconf").env("GNUPGHOME", &home).args(["--kill", "gpg-agent"]).status();
        let _ = std::fs::remove_dir_all(&home);
    }
}
