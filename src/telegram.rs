//! Sends a message to a Telegram chat.

use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::config::TelegramConfig;
use crate::machine::{Machine, RunError};
use crate::probe::message_of;
use crate::settings::Settings;

const LIMIT: Duration = Duration::from_secs(20);

/// Why a chat cannot be used.
#[derive(Debug, Error)]
pub enum ChatError {
    /// A setting is missing or empty in the env file.
    #[error("the setting `{0}` is missing or empty in the env file")]
    Missing(String),
    /// The token cannot be one of Telegram.
    #[error("the setting `{0}` does not hold a Telegram bot token")]
    NotAToken(String),
}

/// Why a message was not delivered.
#[derive(Debug, Error)]
pub enum SendError {
    /// `curl` cannot run.
    #[error(transparent)]
    Run(#[from] RunError),
    /// No answer came.
    #[error("Telegram does not answer: {0}")]
    NoAnswer(String),
    /// Telegram answered that it will not send this.
    #[error("Telegram refused the message: {text}")]
    Refused {
        /// The number Telegram gave, as of HTTP; 0 when it gave none.
        code: u16,
        /// What it said, without the token.
        text: String,
    },
    /// There is no chat to send to.
    #[error("no chat is set, so nobody is told")]
    NoChat,
}

/// Why a message was not delivered, as far as a person can do something about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Telegram does not know a bot with this token.
    WrongToken,
    /// Telegram knows no such chat for this bot.
    WrongChat,
    /// The person never wrote to the bot, so it may not write first.
    NotStarted,
    /// The person blocked the bot.
    Blocked,
    /// The bot is not in the group or channel, or was removed from it.
    NotAMember,
    /// The group got another number.
    Moved,
    /// Telegram wants fewer messages.
    TooMany,
    /// Telegram could not be reached from this machine.
    NoNetwork,
    /// `curl` is not installed.
    NoCurl,
    /// There is no chat.
    NoChat,
    /// Anything else.
    Other,
}

impl SendError {
    /// What went wrong, told apart by what Telegram and `curl` are known to answer.
    #[must_use]
    pub fn why(&self) -> Why {
        match self {
            Self::Run(RunError::Missing(_)) => Why::NoCurl,
            Self::Run(_) | Self::NoAnswer(_) => Why::NoNetwork,
            Self::NoChat => Why::NoChat,
            Self::Refused { code, text } => {
                let text = text.to_ascii_lowercase();
                let says = |part: &str| text.contains(part);
                match code {
                    401 | 404 => Why::WrongToken,
                    429 => Why::TooMany,
                    400 if says("upgraded to a supergroup") => Why::Moved,
                    400 if says("chat not found") || says("chat_id") => Why::WrongChat,
                    403 if says("blocked") => Why::Blocked,
                    403 if says("initiate conversation") => Why::NotStarted,
                    403 if says("not a member") || says("kicked") => Why::NotAMember,
                    _ => Why::Other,
                }
            }
        }
    }
}

/// One chat, and the bot that writes in it.
pub struct Chat {
    token: String,
    id: String,
    /// The env file, whose values stay out of messages about a failure.
    settings: Settings,
}

impl std::fmt::Debug for Chat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chat").finish_non_exhaustive()
    }
}

impl Chat {
    /// Finds the bot and the chat in the env file.
    ///
    /// # Errors
    /// When a setting is missing or cannot be right.
    pub fn new(config: &TelegramConfig, settings: Settings) -> Result<Self, ChatError> {
        let get = |name: &str| {
            settings
                .get(name)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
                .ok_or_else(|| ChatError::Missing(name.to_owned()))
        };
        let (token, id) = (get(&config.token_setting)?, get(&config.chat_setting)?);
        if !is_token(&token) {
            return Err(ChatError::NotAToken(config.token_setting.clone()));
        }
        Ok(Self {
            token,
            id,
            settings,
        })
    }

    /// A chat whose bot and number are given themselves, and not found in an env file. Nothing
    /// when the token cannot be one of Telegram.
    #[must_use]
    pub fn direct(token: String, id: String) -> Option<Self> {
        if !is_token(&token) {
            return None;
        }
        // The token, its half that is the secret, and the chat stay out of messages about a
        // failure. The names say that the values are secret, whatever they look like.
        let secret = token.split_once(':').map_or("", |(_, secret)| secret);
        let settings = Settings::parse(&format!(
            "BOT_TOKEN={token}\nBOT_SECRET={secret}\nCHAT_SECRET={id}\n"
        ));
        Some(Self {
            token,
            id,
            settings,
        })
    }

    /// Sends one message.
    ///
    /// # Errors
    /// When it was not delivered, or nobody can tell.
    pub fn send(&self, machine: &dyn Machine, text: &str) -> Result<(), SendError> {
        #[derive(Deserialize)]
        struct Answer {
            ok: bool,
            #[serde(default)]
            error_code: u16,
            #[serde(default)]
            description: String,
        }
        // Everyone on the machine can read the arguments of a program, so the token goes in another way.
        let request = format!(
            "url = {}\ndata-urlencode = {}\ndata-urlencode = {}\n",
            quoted(&format!(
                "https://api.telegram.org/bot{}/sendMessage",
                self.token
            )),
            quoted(&format!("chat_id={}", self.id)),
            quoted(&format!("text={text}")),
        );
        let args = [
            "--disable",
            "--silent",
            "--show-error",
            "--max-time",
            "15",
            "--proto",
            "=https",
            "--config",
            "-",
        ];
        let output = machine.feed("curl", &args, &request, LIMIT)?;
        match serde_json::from_str::<Answer>(&output.stdout) {
            Ok(answer) if output.success && answer.ok => Ok(()),
            Ok(answer) if output.success => Err(SendError::Refused {
                code: answer.error_code,
                text: message_of(&self.settings, &answer.description),
            }),
            _ => Err(SendError::NoAnswer(message_of(
                &self.settings,
                &output.stderr,
            ))),
        }
    }
}

/// Whether a text can be the token of a bot. It becomes a part of an address, so nothing else may
/// be in it.
#[must_use]
pub fn is_token(token: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-');
    token.contains(':') && token.chars().all(allowed)
}

/// A value in a settings file of `curl`.
pub(crate) fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_cannot_add_a_line_to_the_request() {
        assert_eq!(quoted("a\"\nurl = \"b\\"), r#""a\"\nurl = \"b\\""#);
    }

    #[test]
    fn a_token_that_would_change_the_address_is_refused() {
        let config = TelegramConfig {
            token_setting: "TOKEN".to_owned(),
            chat_setting: "CHAT".to_owned(),
        };
        let chat = |text| Chat::new(&config, Settings::parse(text));
        assert!(chat("TOKEN=12:ab_C-d\nCHAT=-5").is_ok());
        assert!(matches!(
            chat("TOKEN=12:ab/../x\nCHAT=5"),
            Err(ChatError::NotAToken(_))
        ));
        assert!(matches!(
            chat("TOKEN=12:ab\nCHAT="),
            Err(ChatError::Missing(_))
        ));
        assert!(Chat::direct("12:ab_C-d".to_owned(), "-5".to_owned()).is_some());
        assert!(Chat::direct("12:ab/../x".to_owned(), "5".to_owned()).is_none());
    }

    #[test]
    fn what_telegram_and_curl_answer_is_told_apart() {
        let refused = |code, text: &str| SendError::Refused {
            code,
            text: text.to_owned(),
        };
        for (error, why) in [
            (refused(401, "Unauthorized"), Why::WrongToken),
            (refused(404, "Not Found"), Why::WrongToken),
            (refused(400, "Bad Request: chat not found"), Why::WrongChat),
            (
                refused(
                    400,
                    "Bad Request: group chat was upgraded to a supergroup chat",
                ),
                Why::Moved,
            ),
            (
                refused(403, "Forbidden: bot was blocked by the user"),
                Why::Blocked,
            ),
            (
                refused(
                    403,
                    "Forbidden: bot can't initiate conversation with a user",
                ),
                Why::NotStarted,
            ),
            (
                refused(403, "Forbidden: bot is not a member of the channel chat"),
                Why::NotAMember,
            ),
            (
                refused(403, "Forbidden: bot was kicked from the group chat"),
                Why::NotAMember,
            ),
            (refused(429, "Too Many Requests"), Why::TooMany),
            (refused(400, "Bad Request: message is too long"), Why::Other),
            (refused(0, ""), Why::Other),
            (SendError::NoAnswer("timed out".to_owned()), Why::NoNetwork),
            (
                SendError::Run(RunError::Missing("curl".to_owned())),
                Why::NoCurl,
            ),
        ] {
            assert_eq!(error.why(), why, "{error}");
        }
    }
}
