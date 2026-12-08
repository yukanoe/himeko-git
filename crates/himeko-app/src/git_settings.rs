//! The git side of the settings: which git executable runs (saved with the app's settings), and
//! the user's global git configuration shown in Settings (name, email, line endings, commit
//! signing), which lives
//! in `~/.gitconfig` and is read and written through git itself.

use std::path::PathBuf;

use himeko_core::{git, gpg};

const GIT_PATH: &str = "git_path";
/// Which git runs for a repository inside WSL: "wsl" (the default) or "windows".
const WSL_GIT: &str = "wsl_git";

/// Settings of the global git configuration, as Settings shows them.
pub const USER_NAME: &str = "user.name";
pub const USER_EMAIL: &str = "user.email";
pub const AUTOCRLF: &str = "core.autocrlf";
pub const GPG_SIGN: &str = "commit.gpgsign";
pub const SIGNING_KEY: &str = "user.signingkey";
pub const GPG_FORMAT: &str = "gpg.format";

/// The choices for `gpg.format`: the value (`None`: not set, which git takes as openpgp) and its
/// label.
pub const GPG_FORMAT_CHOICES: [(Option<&str>, &str); 3] =
    [(None, "GPG (default)"), (Some("ssh"), "SSH key"), (Some("x509"), "X.509 (gpgsm)")];

/// The choices for `core.autocrlf`: the value (`None`: not set) and its label.
pub const AUTOCRLF_CHOICES: [(Option<&str>, &str); 4] = [
    (None, "Not set"),
    (Some("true"), "true: CRLF on checkout"),
    (Some("input"), "input: LF on commit"),
    (Some("false"), "false: never convert"),
];

/// Runs git with the executable chosen in an earlier run; before any git command.
pub fn init() {
    git::set_git_path(chosen());
    himeko_core::wsl::set_in_windows(wsl_in_windows());
}

/// Settings › Git › Repositories in WSL: Windows' git (`true`) or the distribution's (`false`).
pub fn wsl_in_windows() -> bool {
    crate::settings::get(WSL_GIT).first().is_some_and(|v| v == "windows")
}

/// Runs git for repositories in WSL with Windows' git or the distribution's, and remembers it.
pub fn set_wsl_in_windows(on: bool) {
    crate::settings::set(WSL_GIT, &[if on { "windows" } else { "wsl" }.to_owned()]);
    himeko_core::wsl::set_in_windows(on);
}

/// The git executable picked in Settings; `None`: the first on PATH.
pub fn chosen() -> Option<PathBuf> {
    crate::settings::get(GIT_PATH).into_iter().next().filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// Runs every later git command with `path` (`None`: the first on PATH), and remembers it.
pub fn choose(path: Option<PathBuf>) {
    let saved = path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    crate::settings::set(GIT_PATH, &[saved]);
    git::set_git_path(path);
}

/// One git found on this machine.
#[derive(Clone)]
pub struct Instance {
    pub path: PathBuf,
    /// "2.54.0 (Apple Git-157)"; `None` when it does not run.
    pub version: Option<String>,
}

impl Instance {
    pub fn label(&self) -> String {
        match &self.version {
            Some(v) => format!("{v}  {}", self.path.display()),
            None => format!("{} (does not run)", self.path.display()),
        }
    }
}

/// What the Git page shows, read off the UI thread (it runs git a few times).
#[derive(Clone)]
pub struct GitInfo {
    pub instances: Vec<Instance>,
    /// The first git on PATH, what Automatic runs.
    pub default: Option<PathBuf>,
    pub user_name: String,
    pub user_email: String,
    pub autocrlf: Option<String>,
    /// `commit.gpgsign` is true.
    pub gpg_sign: bool,
    pub signing_key: String,
    /// `gpg.format`, lowercase; `None`: not set (openpgp).
    pub gpg_format: Option<String>,
    /// The gpg git signs with; `None`: not installed.
    pub gpg: Option<gpg::Gpg>,
    /// Its secret keys that can sign.
    pub gpg_keys: Vec<gpg::Key>,
    /// gpg can ask for a key's passphrase in a window (pinentry-mac on macOS); always true
    /// elsewhere, where GnuPG comes with one.
    pub gpg_asks: bool,
}

impl GitInfo {
    pub fn load() -> Self {
        let mut instances: Vec<Instance> =
            git::installations().into_iter().map(|path| Instance { version: git::version_of(&path), path }).collect();
        // A chosen git outside the usual places is still offered.
        if let Some(path) = chosen().filter(|c| c.is_file() && !instances.iter().any(|i| &i.path == c)) {
            instances.push(Instance { version: git::version_of(&path), path });
        }
        let gpg = gpg::find();
        let gpg_keys = gpg.as_ref().and_then(|g| g.signing_keys().ok()).unwrap_or_default();
        let gpg_asks = gpg.as_ref().is_none_or(pinentry_window);
        Self {
            gpg,
            gpg_keys,
            gpg_asks,
            instances,
            default: git::default_git_path().map(|p| p.to_path_buf()),
            user_name: git::global_config(USER_NAME).unwrap_or_default(),
            user_email: git::global_config(USER_EMAIL).unwrap_or_default(),
            autocrlf: git::global_config(AUTOCRLF).map(|v| v.to_ascii_lowercase()),
            gpg_sign: git::global_config(GPG_SIGN).is_some_and(|v| is_true(&v)),
            signing_key: git::global_config(SIGNING_KEY).unwrap_or_default(),
            gpg_format: git::global_config(GPG_FORMAT).map(|v| v.to_ascii_lowercase()),
        }
    }

    /// The label of Automatic: the version and place of the first git on PATH.
    pub fn automatic_label(&self) -> String {
        let default = self.default.as_ref().and_then(|d| self.instances.iter().find(|i| &i.path == d));
        match default {
            Some(i) => format!("Automatic: {}", i.label()),
            None => "Automatic (no git on PATH)".to_owned(),
        }
    }
}

/// On macOS, gpg asks for passphrases in a window only with a pinentry program set in
/// gpg-agent.conf (pinentry-mac) or as GPG Suite's gpg; Homebrew's alone asks on a terminal,
/// which an app has not.
fn pinentry_window(gpg: &gpg::Gpg) -> bool {
    if !cfg!(target_os = "macos") || gpg.path.to_string_lossy().contains("MacGPG2") {
        return true;
    }
    let home = std::env::var_os("GNUPGHOME").map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".gnupg")));
    let conf = home.and_then(|h| std::fs::read_to_string(h.join("gpg-agent.conf")).ok()).unwrap_or_default();
    conf.lines().any(|l| l.trim_start().starts_with("pinentry-program"))
}

/// The key `signing_key` (an id, a fingerprint or an email, as `user.signingkey` takes) names
/// among `keys`.
pub fn is_signing_key(key: &gpg::Key, signing_key: &str) -> bool {
    let wanted = signing_key.trim().trim_start_matches("0x").to_ascii_uppercase();
    !wanted.is_empty()
        && (key.fingerprint.to_ascii_uppercase().ends_with(&wanted)
            || key.user_id.to_ascii_uppercase().contains(&format!("<{wanted}>")))
}

/// A git boolean that is true (`true`, `yes`, `on`, `1`).
fn is_true(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1")
}
