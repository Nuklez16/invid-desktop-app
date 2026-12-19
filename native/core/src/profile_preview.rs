//! Read the public profile sections that Invid.au renders for signed-out visitors.
use crate::{account::Site, avatars};
use scraper::{Html, Selector};

pub struct Connection {
    pub platform: String,
    pub handle: String,
    pub url: String,
}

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

pub(crate) async fn load(id: u64, name: String, fetch_avatar: bool) -> Option<Preview> {
    if id == 0 || name.trim().is_empty() || name.len() > 128 || matches!(name.as_str(), "." | "..")
    {
        return None;
    }
    let path = format!("/profile/{}", crate::inbox::encode(&name));
    let bytes = Site::public_profile_bytes(&path, false, 2 * 1024 * 1024)
        .await
        .ok()??;
    let page = parse(std::str::from_utf8(&bytes).ok()?, id)?;
    let cover = async {
        let path = page.cover.as_deref()?;
        let bytes = Site::public_profile_bytes(path, true, avatars::MAX_BYTES)
            .await
            .ok()??;
        tokio::task::spawn_blocking(move || avatars::decode(&bytes))
            .await
            .ok()?
            .ok()
    };
    let avatar = async {
        let path = page.avatar.as_deref().filter(|_| fetch_avatar)?;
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
