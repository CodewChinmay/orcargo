//! How many lines of a log the page asks for.

/// Without a number in the request.
const USUAL: u32 = 500;
/// The page reads the lines again every few seconds, so there is a firm bound.
const MOST: u32 = 2000;

/// A number of lines of a log that Docker may be asked for: from one to [`MOST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LogLines(u32);

impl LogLines {
    /// Reads the `lines` of a request; without it the usual number is meant.
    ///
    /// # Errors
    /// The sentence for who asked, when it is not a number in the bounds.
    pub(super) fn parse(asked: Option<&str>) -> Result<Self, String> {
        let Some(text) = asked else {
            return Ok(Self(USUAL));
        };
        Some(text)
            .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|text| text.parse().ok())
            .filter(|number| (1..=MOST).contains(number))
            .map(Self)
            .ok_or_else(|| format!("lines is a number from 1 to {MOST}"))
    }

    /// The number itself.
    pub(super) fn get(self) -> u32 {
        self.0
    }
}
