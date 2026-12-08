//! Where an author's avatar comes from, by e-mail address: no account, token or API call.

use md5::{Digest as _, Md5};

/// Pixels asked for: the history's 20 px square at 2x, with room to spare.
const SIZE: u32 = 64;

/// What to show for an author.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Avatar {
    /// Commits made on github.com (`noreply@github.com`): GitHub's own mark, nothing to download.
    GitHubMark,
    /// A picture to download: the first of these that answers.
    Urls(Vec<String>),
    /// The initials only (no e-mail).
    None,
}

/// GitHub answers this ETag (the SHA-256 of the picture) for an address no account has: its
/// generic placeholder, the same for every address and size. Accounts' own pictures come without
/// an ETag. See [`is_github_placeholder`].
pub const GITHUB_PLACEHOLDER_ETAG: &str = "6fc333308ecddc5d9d3c67b9df7f74161551c2cfa5f7229eb1286693ed377401";

/// The answer to a URL from [`for_author`] is GitHub's placeholder (no account has the address),
/// not a picture: try the next URL instead.
pub fn is_github_placeholder(etag: Option<&str>) -> bool {
    etag.is_some_and(|etag| etag.trim().trim_start_matches("W/").trim_matches('"') == GITHUB_PLACEHOLDER_ETAG)
}

/// A GitHub noreply address (`12345+login@users.noreply.github.com`, or the older
/// `login@users.noreply.github.com`) gives the account's own picture. Any other address first
/// the picture of the GitHub account that has it (GitHub matches the address itself, as on
/// github.com, so a company address added to an account works; none: its placeholder, see
/// [`is_github_placeholder`]); then its Gravatar, which answers 404 when there is none; then,
/// when the author's name could be a GitHub login (`jane-doe`), that account's
/// picture: a guess, so tried last, as a common name may belong to someone else. Nothing found: the initials.
pub fn for_author(name: &str, email: &str) -> Avatar {
    let email = email.trim().to_lowercase();
    if email == "noreply@github.com" {
        return Avatar::GitHubMark;
    }
    if let Some(user) = email.strip_suffix("@users.noreply.github.com") {
        let login = user.split_once('+').map_or(user, |(_, login)| login);
        if is_login(login) || login.strip_suffix("[bot]").is_some_and(is_login) {
            return Avatar::Urls(vec![format!("https://avatars.githubusercontent.com/{login}?s={SIZE}")]);
        }
    }
    let mut urls = Vec::new();
    if !email.is_empty() {
        urls.push(format!("https://avatars.githubusercontent.com/u/e?email={}&s={SIZE}", encode(&email)));
        let hash: String = Md5::digest(email.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        urls.push(format!("https://www.gravatar.com/avatar/{hash}?s={SIZE}&d=404"));
    }
    let name = name.trim();
    if is_login(name) {
        urls.push(format!("https://github.com/{name}.png?size={SIZE}"));
    }
    if urls.is_empty() { Avatar::None } else { Avatar::Urls(urls) }
}

/// `s` for a URL's query: everything but unreserved characters percent-encoded.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Could be a GitHub login: letters, digits and single inner hyphens, at most 39 characters.
fn is_login(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 39
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_noreply_then_by_address_then_gravatar() {
        assert_eq!(for_author("GitHub", " NoReply@GitHub.com "), Avatar::GitHubMark);
        assert_eq!(
            for_author("Himeko", "12345+Himeko-Dev@users.noreply.github.com"),
            Avatar::Urls(vec!["https://avatars.githubusercontent.com/himeko-dev?s=64".into()])
        );
        assert_eq!(
            for_author("dependabot[bot]", "49699333+dependabot[bot]@users.noreply.github.com"),
            Avatar::Urls(vec!["https://avatars.githubusercontent.com/dependabot[bot]?s=64".into()])
        );
        // GitHub's picture for the address, then Gravatar's documented example: MD5 of the
        // trimmed, lower-case address. A name with a space is no login: nothing else to try.
        let by_address = "https://avatars.githubusercontent.com/u/e?email=myemailaddress%40example.com&s=64".to_owned();
        let gravatar = "https://www.gravatar.com/avatar/0bc83cb571cd1c50ba6f3e8a78ef1346?s=64&d=404".to_owned();
        assert_eq!(
            for_author("Jane Doe", "MyEmailAddress@example.com "),
            Avatar::Urls(vec![by_address.clone(), gravatar.clone()])
        );
        // A name that could be a login: its GitHub picture after the Gravatar.
        assert_eq!(
            for_author("jane-doe", "MyEmailAddress@example.com"),
            Avatar::Urls(vec![by_address, gravatar, "https://github.com/jane-doe.png?size=64".into()])
        );
        assert_eq!(
            for_author("A B", "a+b@x.jp"),
            Avatar::Urls(vec![
                "https://avatars.githubusercontent.com/u/e?email=a%2Bb%40x.jp&s=64".into(),
                "https://www.gravatar.com/avatar/".to_owned()
                    + &Md5::digest(b"a+b@x.jp").iter().map(|b| format!("{b:02x}")).collect::<String>()
                    + "?s=64&d=404",
            ])
        );
        assert_eq!(for_author("-bad", ""), Avatar::None);
        assert_eq!(for_author("", ""), Avatar::None);
    }

    #[test]
    fn github_placeholder() {
        assert!(is_github_placeholder(Some(&format!("\"{GITHUB_PLACEHOLDER_ETAG}\""))));
        assert!(is_github_placeholder(Some(&format!("W/\"{GITHUB_PLACEHOLDER_ETAG}\""))));
        assert!(!is_github_placeholder(Some("\"abc\"")));
        assert!(!is_github_placeholder(None));
    }
}
