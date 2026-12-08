//! Authors' pictures (Settings > Appearance, off by default), in repositories with a remote on
//! GitHub only: see `himeko_core::avatar` for where they come from (GitHub, which receives the
//! e-mail address, and Gravatar, which receives its MD5 hash). They
//! are downloaded off the UI thread when an author first shows, kept in memory only (the last
//! 256 authors), and drawn in place of the initials once there.

use std::collections::{HashMap, VecDeque};
use std::io::Read as _;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, Image, ImageFormat};
use himeko_core::avatar::{self, Avatar};

/// Authors kept; one more drops the least recently asked for.
const CAPACITY: usize = 256;
/// Largest picture read; a bigger answer is dropped (the initials stay).
const MAX_BYTES: u64 = 1024 * 1024;

enum Slot {
    Loading,
    Ready(Arc<Image>),
    /// No picture (404, a failed download, an unknown format): the initials, without asking again.
    Missing,
}

#[derive(Default)]
struct Cache {
    slots: HashMap<String, Slot>,
    /// Keys, the most recently asked for last.
    order: VecDeque<String>,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);
/// Downloads to start: the cache key, and the URLs to try in turn (see [`init`]).
static WANTED: OnceLock<mpsc::UnboundedSender<(String, Vec<String>)>> = OnceLock::new();

/// Starts the loop that downloads the pictures asked for and redraws the windows as each arrives.
pub fn init(cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded::<(String, Vec<String>)>();
    let _ = WANTED.set(tx);
    cx.spawn(async move |cx| {
        while let Some((key, urls)) = rx.next().await {
            let background = cx.background_executor().clone();
            let foreground = cx.foreground_executor().clone();
            let cx = cx.clone();
            foreground
                .spawn(async move {
                    let image = background.spawn(async move { urls.iter().find_map(|url| download(url)) });
                    let slot = match image.await {
                        Some(image) => Slot::Ready(Arc::new(image)),
                        None => Slot::Missing,
                    };
                    if let Ok(mut cache) = CACHE.lock() {
                        cache.slots.insert(key, slot);
                    }
                    cx.update(|cx| cx.refresh_windows());
                })
                .detach();
        }
    })
    .detach();
}

/// What to draw for an author: their picture once downloaded, the GitHub mark, or
/// nothing (the initials) while it loads, when there is none, or with pictures turned off.
pub enum Shown {
    Picture(Arc<Image>),
    GitHubMark,
    Initials,
}

/// `on_github`: the repository has a remote on GitHub; elsewhere nothing is downloaded.
pub fn for_author(name: &str, email: &str, on_github: bool, cx: &App) -> Shown {
    if !crate::prefs::get(cx).avatars {
        return Shown::Initials;
    }
    let urls = match avatar::for_author(name, email) {
        Avatar::GitHubMark => return Shown::GitHubMark,
        Avatar::None => return Shown::Initials,
        Avatar::Urls(_) if !on_github => return Shown::Initials,
        Avatar::Urls(urls) => urls,
    };
    // One author (address and name) is looked up once.
    let url = format!("{}\u{1f}{}", email.trim().to_lowercase(), name.trim());
    let Ok(mut cache) = CACHE.lock() else { return Shown::Initials };
    let shown = match cache.slots.get(&url) {
        Some(Slot::Ready(image)) => Shown::Picture(image.clone()),
        Some(Slot::Loading | Slot::Missing) => Shown::Initials,
        None => {
            cache.slots.insert(url.clone(), Slot::Loading);
            if let Some(wanted) = WANTED.get() {
                let _ = wanted.unbounded_send((url.clone(), urls));
            }
            Shown::Initials
        }
    };
    cache.order.retain(|k| *k != url);
    cache.order.push_back(url);
    while cache.order.len() > CAPACITY {
        if let Some(old) = cache.order.pop_front() {
            cache.slots.remove(&old);
        }
    }
    shown
}

/// The picture at `url`, or none on any failure: a 404 (Gravatar has none), GitHub's placeholder
/// (no account has the address), the network, a picture too big or in a format not drawn.
fn download(url: &str) -> Option<Image> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).build().new_agent();
    let mut response = agent.get(url).call().ok()?;
    if avatar::is_github_placeholder(response.headers().get("etag").and_then(|v| v.to_str().ok())) {
        return None;
    }
    let mut bytes = Vec::new();
    response.body_mut().as_reader().take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let format = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xFF, 0xD8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => ImageFormat::Webp,
        _ => return None,
    };
    Some(Image::from_bytes(format, bytes))
}
