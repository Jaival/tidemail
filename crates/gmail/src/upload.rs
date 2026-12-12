//! Upload progress: a request body that reports how much of it the connection
//! has taken.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};

const CHUNK: usize = 64 << 10;

/// Progress of one upload, written to `percent` as `from..=to` (a send can
/// take two uploads). A retry starts again at `from`.
#[derive(Debug, Clone)]
pub struct Upload {
    pub percent: Arc<AtomicU8>,
    pub from: u8,
    pub to: u8,
}

/// For callers that show no progress.
impl Default for Upload {
    fn default() -> Self {
        Self {
            percent: Arc::default(),
            from: 0,
            to: 100,
        }
    }
}

impl Upload {
    pub(crate) fn body(&self, data: Bytes) -> reqwest::Body {
        reqwest::Body::wrap(Counted {
            total: data.len(),
            data,
            upload: self.clone(),
        })
    }
}

struct Counted {
    data: Bytes,
    total: usize,
    upload: Upload,
}

impl Body for Counted {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        // Asked for more: the connection took everything before this.
        let Upload { percent, from, to } = &self.upload;
        let sent = self.total - self.data.len();
        let done = usize::from(to - from) * sent / self.total.max(1);
        percent.store(from + done as u8, Ordering::Relaxed);
        if self.data.is_empty() {
            return Poll::Ready(None);
        }
        let n = self.data.len().min(CHUNK);
        Poll::Ready(Some(Ok(Frame::data(self.data.split_to(n)))))
    }

    // Exact, so the request has a `Content-Length`.
    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.data.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_what_the_connection_took() {
        let upload = Upload { from: 50, ..Upload::default() };
        let mut body = Counted {
            data: vec![0; 2 * CHUNK].into(),
            total: 2 * CHUNK,
            upload: upload.clone(),
        };
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let seen: Vec<u8> = (0..3)
            .map(|_| {
                let _ = Pin::new(&mut body).poll_frame(&mut cx);
                upload.percent.load(Ordering::Relaxed)
            })
            .collect();
        assert_eq!(seen, [50, 75, 100]);
    }
}
