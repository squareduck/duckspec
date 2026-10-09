use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

/// Cooperative cancel flag shared between the worker and its in-flight turn.
///
/// Cheap to clone (just an `Arc`). Providers check `is_cancelled()` between
/// protocol lines; the worker flips it when the caller invokes
/// [`crate::AgentHandle::cancel`]. A waiting task can also `await`
/// [`CancelToken::cancelled`].
#[derive(Clone, Default)]
pub struct CancelToken(Arc<Inner>);

#[derive(Default)]
struct Inner {
    flag: AtomicBool,
    cancelled: Notify,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.flag.store(true, Ordering::SeqCst);
        self.0.cancelled.notify_waiters();
    }

    pub fn reset(&self) {
        self.0.flag.store(false, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.flag.load(Ordering::SeqCst)
    }

    /// Resolves once the token is cancelled; immediately if it already is.
    pub async fn cancelled(&self) {
        loop {
            // Created before the check, so a `cancel()` in between still wakes it.
            let notified = self.0.cancelled.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

impl std::fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CancelToken({})", self.is_cancelled())
    }
}
