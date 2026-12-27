//! Channel and category changes sent to the server (1.0.0's channel calls on
//! `VoiceClient`), each with a ticket the answer comes back with.
use super::session::VoiceSession;
use invid_core::{
    sidebar::{Change, ChannelEdit},
    voice::Command,
};
use std::sync::atomic::{AtomicU64, Ordering};

static TICKET: AtomicU64 = AtomicU64::new(1);

/// Sends a change; returns its ticket, which `Voice::channel_change` names
/// when the server answers.
pub fn manage(session: &VoiceSession, change: Change) -> u64 {
    let ticket = TICKET.fetch_add(1, Ordering::Relaxed);
    if let Some(live) = session.viewed_live()
        && !matches!(change, Change::ListFiles { .. })
    {
        live.sequence.changing(std::time::Instant::now());
    }
    session.send(Command::ManageChannels {
        snapshot: session.rows(),
        ticket,
        change,
    });
    ticket
}

pub fn delete_channel(session: &VoiceSession, id: String) {
    manage(session, Change::DeleteChannel { id });
}

pub fn delete_category(session: &VoiceSession, id: String) {
    manage(session, Change::DeleteCategory { id });
}

pub fn make_default(session: &VoiceSession, id: String) {
    manage(
        session,
        Change::EditChannel {
            id,
            edit: ChannelEdit::Default,
        },
    );
}

/// Makes a voice channel the server's AFK channel, or stops using it as that.
pub fn set_afk(session: &VoiceSession, id: String, on: bool) {
    manage(
        session,
        Change::EditChannel {
            id,
            edit: ChannelEdit::Afk(on),
        },
    );
}
