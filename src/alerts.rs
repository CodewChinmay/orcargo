//! Whom the panel tells of problems in the apps it made: one bot of Telegram and one chat.
//!
//! This module does no work on files or the network. [`crate::store`] keeps the sealed value, and
//! [`crate::accounts`] answers the addresses about it.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::secret::{Place, SealError, Secret, Vault};
use crate::telegram::{self, Chat, Why};

/// Where the sealed destination is kept.
const PLACE: Place = Place::new("alert_destination", "sealed", 1);
/// A token of Telegram has about 46 characters.
const LONGEST_TOKEN: usize = 128;

/// Why what was sent cannot be a destination. No sentence holds what was sent.
#[derive(Debug, Error, PartialEq, Eq)]
pub(crate) enum NotADestination {
    /// The token cannot be one of Telegram.
    #[error(
        "this is not a bot token: give the whole text that BotFather showed, a number, a colon, \
         and letters, digits, `_` and `-`"
    )]
    Token,
    /// The chat is neither a number nor the name of a channel.
    #[error(
        "this is not a chat: give its number, which begins with a minus sign for a group, or the \
         name of a public channel beginning with @"
    )]
    Chat,
}

/// The bot and the chat. Neither is ever shown.
#[derive(Deserialize, Serialize)]
pub(crate) struct Destination {
    token: String,
    chat: String,
}

impl fmt::Debug for Destination {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Destination([hidden])")
    }
}

impl Destination {
    /// Reads what a person typed, once. Spaces around either are of the copying.
    pub(crate) fn parse(token: &str, chat: &str) -> Result<Self, NotADestination> {
        let (token, chat) = (token.trim(), chat.trim());
        let number = token.split_once(':').map_or("", |(number, _)| number);
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if token.len() > LONGEST_TOKEN || !digits(number) || !telegram::is_token(token) {
            return Err(NotADestination::Token);
        }
        let channel = chat.strip_prefix('@').is_some_and(|name| {
            (5..=32).contains(&name.len())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        let plain = chat.strip_prefix('-').unwrap_or(chat);
        let numbered = digits(plain) && plain.len() <= 20;
        if !channel && !numbered {
            return Err(NotADestination::Chat);
        }
        Ok(Self {
            token: token.to_owned(),
            chat: chat.to_owned(),
        })
    }

    /// Sealed, to keep it.
    pub(crate) fn seal(&self, vault: &Vault) -> Result<Vec<u8>, SealError> {
        // A struct of two texts is always written.
        let packed = serde_json::to_vec(self).map_err(|_| SealError::Seal)?;
        vault.seal(PLACE, &Secret::from(packed))
    }

    /// What was kept; nothing when it does not open with this key, or is not a destination.
    pub(crate) fn open(vault: &Vault, sealed: &[u8]) -> Option<Self> {
        let packed = vault.open(PLACE, sealed).ok()?;
        let kept: Self = serde_json::from_slice(packed.expose()).ok()?;
        // Checked again: what is kept becomes a part of an address.
        Self::parse(&kept.token, &kept.chat).ok()
    }

    /// The chat, to send to.
    pub(crate) fn chat(self) -> Option<Chat> {
        Chat::direct(self.token, self.chat)
    }
}

/// The text of the test message. It names nobody.
pub(crate) const TEST: &str =
    "Orcargo\nThis is a test. Problems of the apps made in the panel are told here.";

/// A word for the page, and what to do next, in plain words. Neither holds anything of what
/// Telegram or `curl` said.
pub(crate) const fn advice(why: Why) -> (&'static str, &'static str) {
    match why {
        Why::WrongToken => (
            "wrong_token",
            "Telegram does not know a bot with this token. Copy the token again from BotFather \
             and set it here; a token that was revoked there no longer works.",
        ),
        Why::WrongChat => (
            "wrong_chat",
            "Telegram finds no such chat for this bot. Check the chat number: for a group it \
             begins with a minus sign. Then write one message to the bot, or add it to the \
             group, and test again.",
        ),
        Why::NotStarted => (
            "not_started",
            "The bot may not write first. Open the bot in Telegram, press Start or write one \
             message to it, and test again.",
        ),
        Why::Blocked => (
            "blocked",
            "The bot is blocked in this chat. Unblock it in Telegram, press Start, and test again.",
        ),
        Why::NotAMember => (
            "not_a_member",
            "The bot is not in this group or channel. Add it there, in a channel as an \
             administrator, and test again.",
        ),
        Why::Moved => (
            "moved",
            "The group became a supergroup and has a new number. Find the new chat number and \
             set it here.",
        ),
        Why::TooMany => (
            "too_many",
            "Telegram wants fewer messages for now. Wait a minute and test again.",
        ),
        Why::NoNetwork => (
            "no_network",
            "This machine cannot reach api.telegram.org. Check its network, its DNS and its \
             firewall, then test again.",
        ),
        Why::NoCurl => (
            "no_curl",
            "The program `curl` is not installed on this machine. Install it, then test again.",
        ),
        Why::NoChat => (
            "not_set",
            "Nobody is told yet. Set a bot token and a chat first.",
        ),
        Why::Other => (
            "other",
            "Telegram refused the message. The log of the panel says what it answered.",
        ),
    }
}

/// The same for a destination that is kept and cannot be opened.
pub(crate) const UNREADABLE: (&str, &str) = (
    "unreadable",
    "The stored bot and chat cannot be opened with the key of this panel. Set them again.",
);

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "123456:invented-Token_0";

    #[test]
    fn only_what_can_be_a_bot_and_a_chat_is_taken() {
        for chat in ["42", "-1001234567890", "@a_channel", " -42 "] {
            assert!(Destination::parse(TOKEN, chat).is_ok(), "{chat}");
        }
        for chat in ["", "-", "4 2", "@abc", "@with space", "1e3", "--5", "x"] {
            let refused = Destination::parse(TOKEN, chat).unwrap_err();
            assert_eq!(refused, NotADestination::Chat, "{chat}");
        }
        let long = format!("1:{}", "x".repeat(LONGEST_TOKEN));
        for token in ["", "no-colon", ":x", "x:y", "12:ab/../x", "12:a b", &long] {
            let refused = Destination::parse(token, "42").unwrap_err();
            assert_eq!(refused, NotADestination::Token, "{token}");
        }
    }

    #[test]
    fn a_sealed_destination_opens_with_its_key_only_and_nothing_shows_it() {
        let vault = Vault::random().unwrap();
        let destination = Destination::parse(TOKEN, "-42").unwrap();
        assert_eq!(format!("{destination:?}"), "Destination([hidden])");
        let sealed = destination.seal(&vault).unwrap();
        let holds = |text: &str| sealed.windows(text.len()).any(|at| at == text.as_bytes());
        assert!(!holds(TOKEN) && !holds("invented"));
        let opened = Destination::open(&vault, &sealed).unwrap();
        assert_eq!(
            (opened.token.as_str(), opened.chat.as_str()),
            (TOKEN, "-42")
        );
        assert!(opened.chat().is_some());
        assert!(Destination::open(&Vault::random().unwrap(), &sealed).is_none());
        assert!(Destination::open(&vault, b"not sealed").is_none());
    }

    #[test]
    fn every_reason_has_its_own_word_and_no_advice_names_a_secret() {
        let all = [
            Why::WrongToken,
            Why::WrongChat,
            Why::NotStarted,
            Why::Blocked,
            Why::NotAMember,
            Why::Moved,
            Why::TooMany,
            Why::NoNetwork,
            Why::NoCurl,
            Why::NoChat,
            Why::Other,
        ];
        let words: std::collections::BTreeSet<_> = all.iter().map(|why| advice(*why).0).collect();
        assert_eq!(words.len(), all.len());
        assert!(!words.contains(UNREADABLE.0));
    }
}
