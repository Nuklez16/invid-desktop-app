//! Voice event sounds (1.0.0's `sounds.ts`): played when something changes in
//! the live view, through the core's player and the chosen sound pack.
use invid_core::{
    migration::NativeProfile,
    moderation::Board,
    session::Member,
    sounds::{Player, Preferences},
    voice::Voice,
};
use std::sync::Arc;

pub struct Sounds {
    pub prefs: Preferences,
    pub packs: Vec<(String, String)>,
    pub player: Player,
    pub output: String,
    ready: bool,
    poke: u64,
}

impl Sounds {
    pub fn new(profile: &Arc<NativeProfile>) -> Self {
        Self {
            prefs: profile.sounds(),
            packs: profile.sound_packs(),
            player: Player::start(profile),
            output: profile.audio_prefs().output_id,
            ready: false,
            poke: 0,
        }
    }

    pub fn play(&self, id: &str) {
        self.player.play(&self.prefs, id, false, &self.output);
    }

    /// The connection ended or was lost: one sound, then quiet until the
    /// next connection.
    pub fn end(&mut self, reason: &str, quiet: bool) {
        if self.ready && !quiet {
            self.play(reason);
        }
        self.ready = false;
        self.poke = 0;
    }

    /// The sound for what changed between two views, if any.
    pub fn voice_feedback(
        &mut self,
        v: &Voice,
        members: &[Member],
        board: &Board,
        old: Option<(&Voice, &[Member])>,
        quiet: bool,
    ) {
        self.output = v.audio.resolve_opt(v.devices.as_deref(), false).to_owned();
        let poke = board.pokes.last().map_or(0, |p| p.id);
        let event = feedback(v, members, board, old.filter(|_| self.ready), self.poke);
        self.poke = poke;
        self.ready = true;
        if let Some(event) = event
            && !quiet
        {
            self.play(event);
        }
    }
}

/// Which event sound a change plays: the first that applies, as 1.0.0 did.
pub fn feedback(
    v: &Voice,
    members: &[Member],
    board: &Board,
    old: Option<(&Voice, &[Member])>,
    last_poke: u64,
) -> Option<&'static str> {
    let Some((old, old_members)) = old else {
        return Some("connected");
    };
    let poke = board.pokes.last().map_or(0, |p| p.id);
    if poke > last_poke {
        Some("poke")
    } else if v.server_muted && !old.server_muted {
        Some("server_muted")
    } else if v.deafened != old.deafened {
        Some(if v.deafened {
            "sound_muted"
        } else {
            "sound_unmuted"
        })
    } else if v.muted != old.muted {
        Some(if v.muted { "mic_muted" } else { "mic_unmuted" })
    } else if v.channel != old.channel {
        Some(
            if v.notice.as_deref() == Some("You were moved to another channel.") {
                "moved"
            } else {
                "channel_switched"
            },
        )
    } else if v
        .share
        .sharers
        .iter()
        .any(|id| !old.share.sharers.contains(id))
    {
        Some("share_started")
    } else if let Some(room) = &v.channel {
        let count = |list: &[Member]| {
            list.iter()
                .filter(|m| m.id != board.standing.me && m.channel_id.as_ref() == Some(room))
                .count()
        };
        match count(members).cmp(&count(old_members)) {
            std::cmp::Ordering::Greater => Some("user_joined"),
            std::cmp::Ordering::Less => Some("user_left"),
            _ => None,
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_view_connects_then_changes_pick_one_sound() {
        let v = Voice::default();
        let b = Board::default();
        assert_eq!(feedback(&v, &[], &b, None, 0), Some("connected"));
        assert_eq!(feedback(&v, &[], &b, Some((&v, &[])), 0), None);
        let muted = Voice {
            muted: true,
            ..Default::default()
        };
        assert_eq!(
            feedback(&muted, &[], &b, Some((&v, &[])), 0),
            Some("mic_muted")
        );
        let deaf = Voice {
            deafened: true,
            muted: true,
            ..Default::default()
        };
        assert_eq!(
            feedback(&deaf, &[], &b, Some((&v, &[])), 0),
            Some("sound_muted")
        );
    }
}
