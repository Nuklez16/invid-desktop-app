//! Requests with an answer of their own, for a program that has to say what
//! became of each: a bot's. The app shows outcomes in its view instead, where
//! the latest takes the place of the one before.
use crate::{
    community,
    moderation::Action,
    text::{self, Message, Post},
};
use serde_json::Value;
use tokio::sync::oneshot;

/// Why something asked for wasn't done, as far as is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denied {
    pub why: Why,
    /// For a person.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The server refused it, with this code (the voice server's
    /// `docs/protocol.md`), or it was refused here as the server would. How
    /// long to wait is in ms.
    Refused {
        code: String,
        retry_after: Option<u64>,
    },
    /// It can't be done as it was asked, and was never sent.
    Invalid,
    /// It wasn't sent: the connection, or the channel's encryption, isn't
    /// ready. It may work in a moment.
    NotYet,
    /// It was sent and no answer came. It may have been done.
    Unknown,
}

impl Denied {
    /// By the server, in these words.
    pub(crate) fn refused(reply: &Value, message: String) -> Self {
        let code = reply["error"].as_str().unwrap_or_default();
        let plain = |b: u8| b.is_ascii_lowercase() || b == b'_';
        let code = match code.len() <= 32 && code.bytes().all(plain) {
            true => code.to_owned(),
            false => String::new(),
        };
        let retry_after = reply["retryAfter"].as_u64();
        Self {
            why: Why::Refused { code, retry_after },
            message,
        }
    }
    /// Here, as the server would.
    pub(crate) fn as_server(code: &str, message: &str) -> Self {
        Self {
            why: Why::Refused {
                code: code.into(),
                retry_after: None,
            },
            message: message.into(),
        }
    }
    pub(crate) fn not_yet(message: &str) -> Self {
        Self {
            why: Why::NotYet,
            message: message.into(),
        }
    }
    pub(crate) fn unknown() -> Self {
        Self {
            why: Why::Unknown,
            message: "The connection was lost.".into(),
        }
    }
}

impl From<&str> for Denied {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<String> for Denied {
    fn from(message: String) -> Self {
        Self {
            why: Why::Invalid,
            message,
        }
    }
}
/// Where an answer goes. None comes if the connection ends first: then, too,
/// nobody knows.
pub type Answer<T> = oneshot::Sender<Result<T, Denied>>;
pub type Answered<T> = oneshot::Receiver<Result<T, Denied>>;

/// Messages of a channel or thread, oldest first, the deleted among them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub messages: Vec<Message>,
    /// There are older ones.
    pub more: bool,
}

/// What can be asked for with an answer, whichever channel is open.
pub enum Asked {
    /// Deletes, pins or reacts to a message.
    Act(u64, text::Action, Answer<()>),
    /// Posts a message, and gives its number.
    Post(Post, Answer<u64>),
    /// Gives a message of one's own other words.
    Edit {
        channel: String,
        id: u64,
        body: String,
        answer: Answer<()>,
    },
    /// Up to `limit` (at most 100) messages before one, or the latest.
    History {
        channel: String,
        before: Option<u64>,
        limit: usize,
        answer: Answer<Page>,
    },
    Moderate {
        user: u64,
        action: Action,
        answer: Answer<()>,
    },
    /// The server's reply. Only for requests it answers.
    Community(community::Request, Answer<Value>),
}

/// An [`Asked`] and where its answer comes: `ask(|a| Asked::Act(id, x, a))`.
pub fn ask<T>(what: impl FnOnce(Answer<T>) -> Asked) -> (crate::voice::Command, Answered<T>) {
    let (answer, answered) = oneshot::channel();
    (crate::voice::Command::Asked(what(answer)), answered)
}
