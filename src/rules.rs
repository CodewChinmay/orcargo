//! What an environment asks of a release before it may change the stack: which versions it takes, and whether
//! releases are held now. This decides from what it is given and touches nothing.
//!
//! The settings in force are those from before the release, so a release cannot loosen a rule for itself. What
//! it brings counts as well. Going back to an earlier version is never refused here.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::history::{History, Hold};
use crate::people::is_plain;
use crate::text::ProgramText;
use crate::time::utc;
use crate::version::Version;

/// The label of the finding about these rules in a review.
pub const LABEL: &str = "release rules";

/// The longest reason that is written down, in characters.
const LONGEST: usize = 300;

/// What an environment asks of a release.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRules {
    /// The versions it takes; one that fits any of these is good.
    pub versions: Vec<VersionPattern>,
}

/// A form of a version, such as `*.*.*`. A `*` stands for letters and digits, one or more, and for no dot,
/// dash or underscore: so `*.*.*` takes `1.4.0` and refuses `1.4.0-rc1`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct VersionPattern(String);

/// Why a text is no [`VersionPattern`].
#[derive(Debug, Error, PartialEq, Eq)]
#[error("`{0}` is not a form of a version; use letters, digits, dots, dashes, underscores and single `*`, such as *.*.*")]
pub struct PatternError(String);

impl TryFrom<String> for VersionPattern {
    type Error = PatternError;

    fn try_from(text: String) -> Result<Self, PatternError> {
        let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '*');
        let good = !text.is_empty()
            && text.len() <= 128
            && text.chars().all(known)
            && !text.contains("**");
        if good {
            Ok(Self(text))
        } else {
            Err(PatternError(text))
        }
    }
}

impl std::fmt::Display for VersionPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl VersionPattern {
    /// Whether a version has this form.
    #[must_use]
    pub fn takes(&self, version: &Version) -> bool {
        let version = version.to_string();
        let letters: Vec<char> = version.chars().collect();
        // Every place in the version that the pattern can have come to so far.
        let mut places = BTreeSet::from([0]);
        for wanted in self.0.chars() {
            places = places
                .iter()
                .flat_map(|&place| {
                    let rest = letters.iter().skip(place);
                    let fits = if wanted == '*' {
                        rest.take_while(|c| c.is_ascii_alphanumeric()).count()
                    } else {
                        usize::from(rest.take(1).any(|c| *c == wanted))
                    };
                    (1..=fits).map(move |more| place + more)
                })
                .collect();
        }
        places.contains(&letters.len())
    }
}

/// Why somebody holds releases, or lets one through. One line that can be read as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Reason(String);

/// Why a text is no [`Reason`].
#[derive(Debug, Error, PartialEq, Eq)]
#[error("give a reason in words, on one line of at most {LONGEST} characters")]
pub struct ReasonError;

impl TryFrom<String> for Reason {
    type Error = ReasonError;

    fn try_from(text: String) -> Result<Self, ReasonError> {
        text.parse()
    }
}

impl std::str::FromStr for Reason {
    type Err = ReasonError;

    fn from_str(text: &str) -> Result<Self, ReasonError> {
        let text = text.trim();
        let good = text.chars().any(char::is_alphanumeric)
            && text.chars().count() <= LONGEST
            && text.chars().all(is_plain);
        good.then(|| Self(text.to_owned())).ok_or(ReasonError)
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The rules in force before a release brings its own; [`crate::config::in_force`] reads them.
#[derive(Debug, Clone)]
pub enum InForce {
    /// Those of the settings file that is there; nothing when it has none.
    Known(Option<ReleaseRules>),
    /// There is a settings file, and it cannot be read. What it asks is not known, so nothing passes.
    Unreadable,
}

/// Everything that speaks against this version, each as a sentence; empty when it may go on.
#[must_use]
pub fn refusals(
    version: &Version,
    history: Option<&History>,
    before: Option<&InForce>,
    own: Option<&ReleaseRules>,
) -> Vec<ProgramText> {
    let mut said = Vec::new();
    if let Some(history) = history {
        said.extend(history.hold().map(Hold::sentence));
        // A new version on half of the data would make the backup of that half the one to go back to.
        said.extend(history.restore_open().map(|open| {
            format!(
                "the last restore did not finish ({}), so the data may be only partly there",
                open.sentence()
            )
        }));
    }
    let before = match before {
        Some(InForce::Unreadable) => {
            said.push(
                "the settings file in force cannot be read, so its rules are not known".to_owned(),
            );
            None
        }
        Some(InForce::Known(rules)) => rules.as_ref(),
        None => None,
    };
    for rules in before.into_iter().chain(own) {
        let refused = !rules.versions.iter().any(|form| form.takes(version));
        let forms: Vec<_> = rules
            .versions
            .iter()
            .map(|form| format!("`{form}`"))
            .collect();
        let sentence = format!(
            "this environment takes only versions like {}, and not {version}",
            forms.join(" or ")
        );
        if refused && !said.contains(&sentence) {
            said.push(sentence);
        }
    }
    said.into_iter().map(Into::into).collect()
}

/// The refusals as one line.
#[must_use]
pub fn joined(refusals: &[ProgramText]) -> String {
    let all: Vec<_> = refusals.iter().map(ProgramText::as_str).collect();
    all.join("; ")
}

/// A release that went on although something spoke against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LetThrough {
    /// Why, in the words of who let it through.
    pub reason: ProgramText,
    /// What spoke against it.
    pub refusals: Vec<ProgramText>,
}

impl LetThrough {
    /// In one sentence.
    #[must_use]
    pub fn sentence(&self) -> String {
        format!(
            "let through although {}. The reason given: {}",
            joined(&self.refusals),
            self.reason
        )
    }
}

/// Whether a version may change the stack now, as `orcargo hold --for <version> --json` tells it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verdict {
    /// The version of this form.
    pub format: u32,
    /// The hold in force.
    pub hold: Option<Hold>,
    /// What speaks against the version that was asked about.
    #[serde(default)]
    pub refusals: Vec<ProgramText>,
}

impl Verdict {
    /// The form that this program writes and reads.
    pub const FORMAT: u32 = 1;

    /// The hold in words, for a terminal.
    #[must_use]
    pub fn text(&self) -> String {
        let hold = self.hold.as_ref().map_or_else(
            || "Releases are not held.".to_owned(),
            |hold| {
                format!(
                    "Releases are held since {}{}: {}",
                    utc(hold.started),
                    hold.whose(),
                    hold.reason
                )
            },
        );
        let mut lines = vec![hold];
        lines.extend(self.refusals.iter().map(|one| format!("Refused: {one}")));
        lines.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn rules(forms: &[&str]) -> ReleaseRules {
        let form = |text: &&str| VersionPattern::try_from((*text).to_owned()).unwrap();
        ReleaseRules {
            versions: forms.iter().map(form).collect(),
        }
    }

    fn hold() -> Hold {
        Hold {
            started: 100,
            reason: "stock count".into(),
            by: None,
            ended: None,
            ended_by: None,
        }
    }

    fn held() -> History {
        History {
            holds: vec![hold()],
            ..History::default()
        }
    }

    #[test]
    fn a_star_stands_for_one_part_of_a_version() {
        for (form, good, bad) in [
            (
                "*.*.*",
                "1.4.0 10.20.30",
                "1.4 1.4.0-rc1 1.4.0.1 v1.4.0. .1.2",
            ),
            ("*.*.*-rc*", "1.4.0-rc1", "1.4.0 1.4.0-rc 1.4.0-beta1"),
            ("2.*.*", "2.0.1", "1.0.1 22.0.1"),
            ("stable", "stable", "stable2 unstable"),
            ("*1*", "x1y 111", "1 x1"),
        ] {
            let form = VersionPattern::try_from(form.to_owned()).unwrap();
            for one in good.split(' ') {
                assert!(form.takes(&version(one)), "{form} takes {one}");
            }
            for one in bad.split(' ').filter_map(|one| one.parse().ok()) {
                assert!(!form.takes(&one), "{form} refuses {one}");
            }
        }
        for wrong in ["", "**", "1.4 ", "v$X", "[0-9]"] {
            assert!(
                VersionPattern::try_from(wrong.to_owned()).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_release_cannot_loosen_the_rule_for_itself_and_can_make_it_stricter() {
        let candidate = version("1.4.0-rc1");
        let strict = rules(&["*.*.*"]);
        let loose = rules(&["*.*.*", "*.*.*-rc*"]);
        let known = |rules: &ReleaseRules| InForce::Known(Some(rules.clone()));
        let refused = |before: Option<&InForce>, own| refusals(&candidate, None, before, own).len();
        assert_eq!(refused(Some(&known(&strict)), Some(&loose)), 1);
        assert_eq!(refused(Some(&known(&strict)), None), 1);
        assert_eq!(refused(Some(&known(&loose)), Some(&strict)), 1);
        assert_eq!(refused(Some(&known(&loose)), Some(&loose)), 0);
        assert_eq!(refused(None, None), 0);
        // One rule that is there twice is said once.
        assert_eq!(refused(Some(&known(&strict)), Some(&strict)), 1);
        // What cannot be known does not count as good.
        assert_eq!(refused(Some(&InForce::Unreadable), Some(&loose)), 1);
    }

    #[test]
    fn a_hold_refuses_every_version_and_says_why() {
        let said = refusals(&version("1.4.0"), Some(&held()), None, None);
        assert_eq!(
            joined(&said),
            "releases are held since 1970-01-01 00:01:40+00: stock count"
        );
    }

    #[test]
    fn a_reason_is_one_line_of_words() {
        assert_eq!("  a fix ".parse::<Reason>().unwrap().to_string(), "a fix");
        for wrong in ["", "   ", "...", "a\nb", "a\u{202e}b", &"x".repeat(301)] {
            assert_eq!(wrong.parse::<Reason>(), Err(ReasonError), "{wrong:?}");
        }
    }
}
