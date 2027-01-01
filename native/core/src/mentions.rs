//! Protocol 2 preserves the v2 plaintext's JSON key order. Keep the same
//! token boundaries and first-occurrence ordering as the 1.0.0 client.
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Mentions {
    pub(crate) users: Vec<u64>,
    pub(crate) roles: Vec<String>,
    pub(crate) everyone: bool,
    pub(crate) here: bool,
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The person a `<@...>` token names. A bot's number has 16 digits; apps from
/// before bots take 15 at most, and show the token as it is.
pub(crate) fn user_id(token: &str) -> Option<u64> {
    let whole = (1..=16).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_digit());
    (whole.then(|| token.parse().ok())?).filter(|id| (1..1 << 53).contains(id))
}

impl Mentions {
    pub(crate) fn includes(
        &self,
        me: u64,
        roles: &[String],
        suppress_everyone: bool,
        suppress_roles: bool,
    ) -> bool {
        self.users.contains(&me)
            || (!suppress_everyone && (self.everyone || self.here))
            || (!suppress_roles && self.roles.iter().any(|id| roles.contains(id)))
    }
    pub(crate) fn extract(text: &str) -> Option<Self> {
        let mut out = Self::default();
        for (i, _) in text.match_indices('@') {
            let after = &text[i + 1..];
            let prev = i.checked_sub(1).map(|j| text.as_bytes()[j]);
            if prev == Some(b'<')
                && let Some((token, _)) = after.split_once('>')
            {
                if let Some(role) = token.strip_prefix('&')
                    && (1..=64).contains(&role.len())
                    && role.bytes().all(|b| word(b) || b == b'-')
                {
                    if !out.roles.iter().any(|s| s == role) {
                        out.roles.push(role.into());
                    }
                    continue;
                }
                if let Some(user) = user_id(token) {
                    if !out.users.contains(&user) {
                        out.users.push(user);
                    }
                    continue;
                }
            }
            if prev.is_some_and(|b| word(b) || b == b'@') {
                continue;
            }
            let standalone = |name: &str| {
                after
                    .strip_prefix(name)
                    .is_some_and(|rest| !rest.bytes().next().is_some_and(word))
            };
            out.everyone |= standalone("everyone");
            out.here |= standalone("here");
        }
        (out != Self::default()).then_some(out)
    }
    pub(crate) fn within_limits(&self) -> bool {
        self.users.len() <= 20 && self.roles.len() <= 5
    }

    pub(crate) fn agrees(&self, other: &serde_json::Value) -> bool {
        let Ok(other) = serde_json::from_value::<Self>(other.clone()) else {
            return false;
        };
        self.everyone == other.everyone
            && self.here == other.here
            && self.users.len() == other.users.len()
            && self.roles.len() == other.roles.len()
            && self.users.iter().all(|u| other.users.contains(u))
            && self.roles.iter().all(|r| other.roles.contains(r))
    }
}

#[test]
fn a_bots_number_is_mentioned_like_a_persons() {
    let bot = 1u64 << 52;
    let tags = Mentions::extract(&format!(
        "<@{bot}> <@9007199254740992> <@01234567890123456>"
    ));
    assert_eq!(tags.unwrap().users, [bot]);
}

#[test]
fn tokens_have_legacy_boundaries_order_and_limits() {
    assert_eq!(
        Mentions::extract("name@here.com @@everyone @here2 <@0> <@&bad!>"),
        None
    );
    let tags = Mentions::extract("✓<@9> <@3> <@9> <@&mod-1> @here. @everyone").unwrap();
    assert_eq!(
        serde_json::to_string(&tags).unwrap(),
        r#"{"users":[9,3],"roles":["mod-1"],"everyone":true,"here":true}"#
    );
    assert!(
        tags.agrees(
            &serde_json::json!({"roles":["mod-1"],"everyone":true,"here":true,"users":[3,9]})
        )
    );
    assert!(!tags.agrees(&serde_json::Value::Null));
    assert!(
        !Mentions::extract(&(1..=21).map(|id| format!("<@{id}>")).collect::<String>())
            .unwrap()
            .within_limits()
    );
}
