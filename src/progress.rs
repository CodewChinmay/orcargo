//! How far a deployment is, in words that a program can read. The person who follows it, on the page or
//! in a terminal, gets these next to the lines of text.

use serde::{Deserialize, Serialize};

use crate::version::Version;

/// A part of a deployment, in the order in which they come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Looking at the server and the release, without changing anything.
    Review,
    /// Waiting for a person to agree.
    Approval,
    /// Sending the files of the release.
    Send,
    /// Starting the work on the server.
    Start,
    /// The server works by itself; this side only reads along.
    Server,
    /// Comparing what runs with what was reviewed.
    Verify,
}

/// Whether the images that run are the ones that were reviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Artifact {
    /// Every one of them.
    Matches,
    /// At least one is another image.
    Differs,
    /// It could not be compared.
    Unknown,
}

/// The release that a deployment brings, and the review it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRef {
    /// The version.
    pub version: Version,
    /// The full commit of its tag.
    pub revision: String,
    /// The id of the review that was agreed to.
    pub review: String,
    /// The SSH address.
    pub address: String,
    /// The folder on the server.
    pub folder: String,
    /// The number that names this one deployment, here and in the history on the server; empty when
    /// an older Orcargo wrote it down.
    #[serde(default)]
    pub deployment: String,
}
