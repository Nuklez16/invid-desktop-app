//! What a profile card shows: the cover, the friends and the linked
//! accounts. Read from the website's card endpoint (`/mobile/user/:id/card`),
//! or from the public profile page where the website has none. Kept for ten
//! minutes, and one load serves every card that asks while it runs, so a
//! card readied on hover opens at once.
use crate::{account::Site, avatars};
use scraper::{Html, Selector};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// How long a card is shown without loading it again.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// A card that could not be read is tried again after this.
const RETRY: Duration = Duration::from_secs(30);
/// Covers kept: their file names change when they do, so they never go
/// stale, but each is a large picture.
const COVERS: usize = 48;

#[derive(Clone)]
pub struct Connection {
    pub platform: String,
    pub handle: String,
    pub url: String,
}

#[derive(Clone)]
pub struct Preview {
    pub cover: Option<avatars::Avatar>,
    pub avatar: Option<avatars::Avatar>,
    pub friends: Vec<u64>,
    pub connections: Vec<Connection>,
}

struct Page {
    cover: Option<String>,
    avatar: Option<String>,
    friends: Vec<u64>,
    connections: Vec<Connection>,
}

enum Slot {
    Loading(watch::Receiver<Option<Option<Arc<Preview>>>>),
    Ready(Instant, Option<Arc<Preview>>),
}

/// Cards and covers already read this run.
#[derive(Clone, Default)]
pub(crate) struct Cache {
    cards: Arc<Mutex<HashMap<u64, Slot>>>,
    covers: Arc<Mutex<Vec<(String, avatars::Avatar)>>>,
}

impl Cache {
    /// The card for `id`: kept, being read, or read now. A kept card past
    /// [`FRESH`] is shown as it is and read again behind it.
    pub(crate) async fn get(
        &self,
        runtime: &tokio::runtime::Handle,
        inbox: crate::inbox::Inbox,
        id: u64,
        name: String,
    ) -> Option<Arc<Preview>> {
        let mut wait = {
            let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            match cards.get(&id) {
                Some(Slot::Ready(at, card)) => {
                    let age = at.elapsed();
                    let card = card.clone();
                    let stale = if card.is_some() {
                        age > FRESH
                    } else {
                        age > RETRY
                    };
                    if !stale {
                        return card;
                    }
                    if card.is_some() {
                        self.start(&mut cards, runtime, inbox, id, name);
                        return card;
                    }
                    self.start(&mut cards, runtime, inbox, id, name)
                }
                Some(Slot::Loading(rx)) => rx.clone(),
                None => self.start(&mut cards, runtime, inbox, id, name),
            }
        };
        loop {
            if let Some(card) = wait.borrow_and_update().clone() {
                return card;
            }
            wait.changed().await.ok()?;
        }
    }

    fn start(
        &self,
        cards: &mut HashMap<u64, Slot>,
        runtime: &tokio::runtime::Handle,
        inbox: crate::inbox::Inbox,
        id: u64,
        name: String,
    ) -> watch::Receiver<Option<Option<Arc<Preview>>>> {
        let (tx, rx) = watch::channel(None);
        // A card already shown stays shown while it is read again.
        if !matches!(cards.get(&id), Some(Slot::Ready(_, Some(_)))) {
            cards.insert(id, Slot::Loading(rx.clone()));
        }
        let cache = self.clone();
        runtime.spawn(async move {
            let card = load(&cache, &inbox, id, name).await.map(Arc::new);
            cache
                .cards
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, Slot::Ready(Instant::now(), card.clone()));
            let _ = tx.send(Some(card));
        });
        rx
    }

    fn cover(&self, path: &str) -> Option<avatars::Avatar> {
        let covers = self.covers.lock().unwrap_or_else(|e| e.into_inner());
        covers
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, a)| a.clone())
    }

    fn keep_cover(&self, path: String, cover: avatars::Avatar) {
        let mut covers = self.covers.lock().unwrap_or_else(|e| e.into_inner());
        covers.retain(|(p, _)| *p != path);
        if covers.len() >= COVERS {
            covers.remove(0);
        }
        covers.push((path, cover));
    }
}

/// The website's card for `id`; `None` where it has no such endpoint yet,
/// or it could not be read.
async fn card(inbox: &crate::inbox::Inbox, id: u64) -> Option<Page> {
    let reply = inbox.profile_card(id).await.ok()?;
    read_card(&reply, id)
}

fn read_card(reply: &Value, id: u64) -> Option<Page> {
    let card = reply.get("card")?;
    if card.get("id")?.as_u64()? != id {
        return None;
    }
    let mut friends: Vec<u64> = card
        .get("friendIds")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_u64)
                .filter(|f| *f > 0 && *f != id)
                .take(5000)
                .collect()
        })
        .unwrap_or_default();
    friends.sort_unstable();
    friends.dedup();
    let connections = card
        .get("connections")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let text = |key| row.get(key).and_then(Value::as_str).map(str::trim);
                    let (platform, handle, url) =
                        (text("platform")?, text("handle")?, text("url")?);
                    (social_url(url) && !platform.is_empty() && !handle.is_empty()).then(|| {
                        Connection {
                            platform: platform.chars().take(32).collect(),
                            handle: handle.chars().take(72).collect(),
                            url: url.into(),
                        }
                    })
                })
                .take(8)
                .collect()
        })
        .unwrap_or_default();
    let path = |key| card.get(key).and_then(Value::as_str);
    Some(Page {
        cover: path("bannerUrl").and_then(cover_path),
        avatar: path("avatarUrl").and_then(avatars::avatar_path),
        friends,
        connections,
    })
}

/// The public page, read as a signed-out visitor sees it.
async fn page(id: u64, name: &str) -> Option<Page> {
    let path = format!("/profile/{}", crate::inbox::encode(name));
    let bytes = Site::public_profile_bytes(&path, false, 2 * 1024 * 1024)
        .await
        .ok()??;
    parse(std::str::from_utf8(&bytes).ok()?, id)
}

async fn load(
    cache: &Cache,
    inbox: &crate::inbox::Inbox,
    id: u64,
    name: String,
) -> Option<Preview> {
    if id == 0 || name.trim().is_empty() || name.len() > 128 || matches!(name.as_str(), "." | "..")
    {
        return None;
    }
    let page = match card(inbox, id).await {
        Some(page) => page,
        None => page(id, &name).await?,
    };
    let cover = async {
        let path = page.cover.clone()?;
        if let Some(kept) = cache.cover(&path) {
            return Some(kept);
        }
        let bytes = Site::public_profile_bytes(&path, true, avatars::MAX_BYTES)
            .await
            .ok()??;
        let cover = tokio::task::spawn_blocking(move || avatars::decode(&bytes))
            .await
            .ok()?
            .ok()?;
        cache.keep_cover(path, cover.clone());
        Some(cover)
    };
    let avatar = async {
        let path = page.avatar.as_deref()?;
        let bytes = Site::avatar_bytes(path, avatars::MAX_BYTES).await.ok()??;
        tokio::task::spawn_blocking(move || avatars::decode(&bytes))
            .await
            .ok()?
            .ok()
    };
    let (cover, avatar) = tokio::join!(cover, avatar);
    Some(Preview {
        cover,
        avatar,
        friends: page.friends,
        connections: page.connections,
    })
}

fn parse(html: &str, id: u64) -> Option<Page> {
    let doc = Html::parse_document(html);
    let find = |selector| Selector::parse(selector).expect("static profile selector");
    let photo = doc
        .select(&find(
            ".profile-summary .profile-avatar img[data-avatar-user-id]",
        ))
        .next()?;
    if photo.attr("data-avatar-user-id")?.parse::<u64>().ok()? != id {
        return None;
    }
    let avatar = photo.attr("src").and_then(avatars::avatar_path);
    let cover = doc
        .select(&find("img.profile-banner__image[src]"))
        .next()
        .and_then(|item| item.attr("src"))
        .and_then(cover_path);
    let mut friends: Vec<_> = doc
        .select(&find("#profile-friends a.profile-friend[href]"))
        .filter_map(|item| {
            item.attr("href")?
                .strip_prefix("/profile/id/")?
                .parse()
                .ok()
        })
        .collect();
    friends.sort_unstable();
    friends.dedup();
    let label = find(".profile-social__label");
    let link = find("a.profile-social__value[href]");
    let connections = doc
        .select(&find(
            "[aria-labelledby=profile-socials-title] .profile-social",
        ))
        .filter_map(|row| {
            let platform = row.select(&label).next()?.text().collect::<String>();
            let url = row.select(&link).next()?;
            let handle = url.text().collect::<String>();
            let href = url.attr("href")?;
            social_url(href).then(|| Connection {
                platform: platform.trim().chars().take(32).collect(),
                handle: handle.trim().chars().take(72).collect(),
                url: href.into(),
            })
        })
        .filter(|connection| !connection.platform.is_empty() && !connection.handle.is_empty())
        .take(8)
        .collect();
    Some(Page {
        cover,
        avatar,
        friends,
        connections,
    })
}

fn cover_path(path: &str) -> Option<String> {
    let path = path.strip_prefix("https://invid.au").unwrap_or(path);
    let name = path
        .strip_prefix("/uploads/banners/")
        .or_else(|| path.strip_prefix("/uploads/team_banners/"))?;
    (!name.is_empty()
        && name.len() <= 128
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
    .then(|| path.into())
}

fn social_url(url: &str) -> bool {
    let Ok(uri) = url.parse::<hyper::Uri>() else {
        return false;
    };
    if uri.scheme_str() != Some("https")
        || uri.port().is_some()
        || url.len() > 1024
        || uri
            .authority()
            .is_none_or(|authority| authority.as_str().contains('@'))
    {
        return false;
    }
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    matches!(
        host.strip_prefix("www.").unwrap_or(&host),
        "steamcommunity.com"
            | "twitch.tv"
            | "discord.com"
            | "youtube.com"
            | "youtu.be"
            | "xbox.com"
            | "playstation.com"
            | "battlenet.com"
            | "battle.net"
            | "faceit.com"
            | "riotgames.com"
            | "tracker.gg"
            | "x.com"
            | "twitter.com"
            | "instagram.com"
            | "tiktok.com"
            | "kick.com"
            | "github.com"
            | "facebook.com"
            | "reddit.com"
    )
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_card_endpoint_is_read_and_checked() {
        let reply = serde_json::json!({"success": true, "card": {
            "id": 7,
            "username": "lockjaw",
            "avatarUrl": "/uploads/avatars/a.png",
            "bannerUrl": "https://invid.au/uploads/banners/b.webp",
            "friendIds": [12, 3, 12, 7, 0],
            "friendsHidden": false,
            "connections": [
                {"platform": "Steam", "handle": "lj", "url": "https://steamcommunity.com/profiles/765"},
                {"platform": "Bad", "handle": "x", "url": "http://insecure.example/x"},
                {"platform": "", "handle": "x", "url": "https://x.com/x"}
            ]
        }});
        let page = read_card(&reply, 7).unwrap();
        assert_eq!(page.cover.as_deref(), Some("/uploads/banners/b.webp"));
        assert_eq!(page.avatar.as_deref(), Some("/uploads/avatars/a.png"));
        assert_eq!(page.friends, [3, 12]);
        assert_eq!(page.connections.len(), 1);
        assert_eq!(page.connections[0].platform, "Steam");
        // Another account's card, or none, is not used.
        assert!(read_card(&reply, 8).is_none());
        assert!(read_card(&serde_json::json!({"success": false}), 7).is_none());
        let bare = read_card(
            &serde_json::json!({"card": {"id": 7, "bannerUrl": "/elsewhere/b.png"}}),
            7,
        )
        .unwrap();
        assert!(bare.cover.is_none() && bare.friends.is_empty());
    }
    use super::*;

    #[test]
    fn profile_preview_reads_only_the_matching_public_sections() {
        let html = r#"
            <img class="profile-banner__image" src="/uploads/banners/cover.webp">
            <div class="profile-summary"><div class="profile-avatar">
                <img data-avatar-user-id="23" src="/uploads/avatars/avatar.webp">
            </div></div>
            <section aria-labelledby="profile-socials-title">
                <div class="profile-social">
                    <a class="profile-social__value" href="https://steamcommunity.com/id/example">Example</a>
                    <span class="profile-social__label">Steam</span>
                </div>
                <div class="profile-social">
                    <a class="profile-social__value" href="https://steamcommunity.com@example.net/id/example">Other</a>
                    <span class="profile-social__label">Steam</span>
                </div>
            </section>
            <a class="profile-friend" href="/profile/id/55">Outside the friends list</a>
            <dialog id="profile-friends">
                <a class="profile-friend" href="/profile/id/19">One</a>
                <a class="profile-friend" href="/profile/id/19">Duplicate</a>
            </dialog>
        "#;
        assert!(parse(html, 24).is_none());
        let page = parse(html, 23).unwrap();
        assert_eq!(page.cover.as_deref(), Some("/uploads/banners/cover.webp"));
        assert_eq!(page.friends, [19]);
        assert_eq!(page.connections.len(), 1);
        assert_eq!(page.connections[0].platform, "Steam");
        assert!(cover_path("/uploads/banners/../other.png").is_none());
        assert!(cover_path("https://example.net/uploads/banners/cover.webp").is_none());
    }
}
