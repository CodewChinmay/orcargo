//! Taking in a file, which is far larger than anything else that is sent here. It goes to the disk as it arrives and
//! is never held in memory.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Extension, State};
use axum::http::{Response, StatusCode};
use http_body_util::BodyExt as _;
use tokio::sync::mpsc;

use super::api::{answer, Served};
use super::entry::{busy, refused, text, Known};
use super::server::Slot;
use crate::asker::Caller;
use crate::uploads::Piece;

/// How long a sender may send nothing at all.
const STALL: Duration = Duration::from_secs(30);
/// How long a file may take in all, so that a slow sender does not keep everybody else out.
const LONGEST: Duration = Duration::from_hours(1);
/// How many parts wait for the disk.
const PARTS: usize = 4;

/// Keeps the file of a request, and answers with its id. Who asks is settled before a request gets here.
pub(super) async fn take<M>(
    State(served): State<Arc<Served<M>>>,
    Extension(slot): Extension<Slot>,
    Extension(caller): Extension<Caller>,
    Extension(known): Extension<Arc<Known>>,
    mut body: Body,
) -> Response<Body> {
    let (Some(accounts), Some(person)) = (served.accounts.clone(), caller.asker.person()) else {
        return refused(StatusCode::NOT_FOUND);
    };
    // One at a time: they are large, and nobody needs two.
    let Ok(turn) = served.uploads.clone().try_acquire_owned() else {
        return busy("another file is being sent to this panel; try again when it is here");
    };
    slot.hold(Arc::new((known, turn)));
    let (sender, mut parts) = mpsc::channel(PARTS);
    let writer =
        tokio::task::spawn_blocking(move || accounts.keep_file(person, || parts.blocking_recv()));
    let pass_on = async {
        loop {
            let piece = match tokio::time::timeout(STALL, body.frame()).await {
                Ok(Some(Ok(frame))) => match frame.into_data() {
                    Ok(data) => Piece::More(data),
                    Err(_) => continue,
                },
                Ok(None) => Piece::End,
                // Without its end, the file is not kept.
                Err(_) | Ok(Some(Err(_))) => return,
            };
            let ended = matches!(piece, Piece::End);
            // The writer has gone when it refused the file; it says why.
            if sender.send(piece).await.is_err() || ended {
                return;
            }
        }
    };
    drop(tokio::time::timeout(LONGEST, pass_on).await);
    drop(sender);
    match writer.await {
        Ok(Ok(json)) => text(StatusCode::OK, "application/json", json),
        Ok(Err(refusal)) => answer(refusal),
        Err(_) => refused(StatusCode::INTERNAL_SERVER_ERROR),
    }
}
