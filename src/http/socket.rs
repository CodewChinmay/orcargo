//! The limits that hold on the bytes themselves, below anything that reads them as HTTP.

use std::future::Future as _;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Sleep;

use super::{LARGEST, PATIENCE};

/// Whether an answer of our own is on its way.
#[derive(Debug, Clone, Default)]
pub(crate) struct Spoken(Arc<AtomicBool>);

impl Spoken {
    pub(crate) fn allow(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn is_allowed(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How many bytes a connection may send, headers and body together: [`LARGEST`] until somebody who may send more
/// is known.
#[derive(Debug, Clone)]
pub(crate) struct Room(Arc<AtomicUsize>);

impl Default for Room {
    fn default() -> Self {
        Self(Arc::new(AtomicUsize::new(LARGEST)))
    }
}

impl Room {
    pub(crate) fn widen(&self, most: usize) {
        self.0.store(most, Ordering::Relaxed);
    }
}

/// A connection that
/// - takes no more than its [`Room`],
/// - gives up on a reader that accepts nothing for [`PATIENCE`],
/// - sends nothing before the request reached us. The HTTP library answers what it cannot read by
///   itself, without our security headers; such a request is closed without a word instead.
pub(crate) struct Socket {
    stream: TcpStream,
    spoken: Spoken,
    room: Room,
    read: usize,
    stalled: Option<Pin<Box<Sleep>>>,
}

impl Socket {
    pub(crate) fn new(stream: TcpStream, spoken: Spoken, room: Room) -> Self {
        Self {
            stream,
            spoken,
            room,
            read: 0,
            stalled: None,
        }
    }

    /// Ends a write that makes no progress for too long.
    fn limit<T>(
        &mut self,
        context: &mut Context<'_>,
        written: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if written.is_ready() {
            self.stalled = None;
            return written;
        }
        let stalled = self
            .stalled
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(PATIENCE)));
        ready!(stalled.as_mut().poll(context));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Socket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.stream).poll_read(context, buffer))?;
        let count = buffer.filled().len().saturating_sub(before);
        self.read = self.read.saturating_add(count);
        Poll::Ready(if self.read > self.room.0.load(Ordering::Relaxed) {
            Err(io::ErrorKind::InvalidData.into())
        } else {
            Ok(())
        })
    }
}

impl AsyncWrite for Socket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if !self.spoken.is_allowed() {
            return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
        }
        let written = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.limit(context, written)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}
