//! Mentions of many at once, which a bot has to ask for: one that repeats
//! what somebody wrote would otherwise call everyone on their behalf.
use serde::Deserialize;

/// Whom a message may mention beside single people.
#[derive(Default, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Allowed {
    /// `@everyone` and `@here`.
    pub everyone: bool,
    /// Roles, by id.
    pub roles: Vec<String>,
}

/// Looks like nothing, and makes a mention plain words.
const BREAK: char = '\u{200b}';

/// The text with every other mention broken by an invisible character after
/// its `@`. The core signs whom a message mentions by reading its text, so
/// that is where it has to be done. Nothing but `@` before these words or a
/// role is touched.
pub fn only(text: &str, allowed: &Allowed) -> String {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (i, _) in text.match_indices('@') {
        let (before, after) = (&text[..i], &text[i + 1..]);
        let stop = if before.ends_with('<') && after.starts_with('&') {
            let role = after[1..].split_once('>').map(|(role, _)| role);
            role.is_some_and(|role| !allowed.roles.iter().any(|r| r == role))
        } else {
            // `name@here.com` mentions nobody.
            let apart = !before.bytes().last().is_some_and(|b| word(b) || b == b'@');
            let many = ["everyone", "here"].iter().any(|name| {
                (after.strip_prefix(name)).is_some_and(|r| !r.bytes().next().is_some_and(word))
            });
            !allowed.everyone && apart && many
        };
        if stop {
            out.push_str(&text[done..=i]);
            out.push(BREAK);
            done = i + 1;
        }
    }
    out.push_str(&text[done..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str, allowed: &Allowed) -> String {
        only(text, allowed).replace(BREAK, "~")
    }

    #[test]
    fn many_are_mentioned_only_when_asked_for() {
        let none = Allowed::default();
        for (text, safe) in [
            ("@everyone, @here!", "@~everyone, @~here!"),
            ("a <@&mods> and <@11>", "a <@~&mods> and <@11>"),
            ("<@everyone> (@here)", "<@~everyone> (@~here)"),
            ("✓@everyone\n@here", "✓@~everyone\n@~here"),
            ("`@everyone`", "`@~everyone`"),
        ] {
            assert_eq!(shown(text, &none), safe);
            // Once is enough.
            assert_eq!(only(&only(text, &none), &none), only(text, &none));
        }
        for plain in [
            "me@here.com",
            "@@everyone",
            "@hereabouts",
            "@everyone_",
            "<@&open",
            "@",
        ] {
            assert_eq!(shown(plain, &none), plain);
        }
    }

    #[test]
    fn what_is_allowed_stays() {
        let some = Allowed {
            everyone: false,
            roles: vec!["mods".into()],
        };
        assert_eq!(
            shown("<@&mods> <@&crew> @here", &some),
            "<@&mods> <@~&crew> @~here"
        );
        let all = Allowed {
            everyone: true,
            roles: Vec::new(),
        };
        assert_eq!(
            shown("@everyone @here <@&mods>", &all),
            "@everyone @here <@~&mods>"
        );
    }
}
