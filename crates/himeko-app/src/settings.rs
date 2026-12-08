//! Settings remembered between runs, in `<config dir>/himeko-git/settings` (`%APPDATA%` on
//! Windows, `~/Library/Application Support` on macOS, `$XDG_CONFIG_HOME` or `~/.config` on
//! Linux): `key=value` lines, a key repeated for a list. Failing to read or write costs only the
//! remembered values.

use std::path::PathBuf;

/// The settings file, when the OS has a config directory.
pub fn file() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("himeko-git").join("settings"))
}

fn read() -> String {
    file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()
}

/// Every value of `key`, in order.
pub fn get(key: &str) -> Vec<String> {
    values(&read(), key)
}

/// Replaces the values of `key`, keeping every other line.
pub fn set(key: &str, new: &[String]) {
    let Some(file) = file() else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, replace(&read(), key, new));
}

fn values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_owned()))
        .collect()
}

fn replace(text: &str, key: &str, new: &[String]) -> String {
    let mut out: String = text
        .lines()
        .filter(|l| !l.split_once('=').is_some_and(|(k, _)| k.trim() == key))
        .map(|l| format!("{l}\n"))
        .collect();
    for v in new {
        out.push_str(&format!("{key}={v}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_key_keeps_the_others() {
        let text = "appearance=dark\nrepo=C:/a\nrepo=D:/b=c\n";
        assert_eq!(values(text, "repo"), ["C:/a", "D:/b=c"]);
        let text = replace(text, "repo", &["E:/x".to_owned()]);
        assert_eq!(text, "appearance=dark\nrepo=E:/x\n");
        assert_eq!(values(&replace(&text, "appearance", &[]), "appearance"), Vec::<String>::new());
    }
}
