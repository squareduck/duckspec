//! Line pumps: a task reads a byte stream and pushes whole lines onto a
//! channel, so the agent loop can `select!` over its inputs without holding a
//! `read_line` that is not cancel-safe.

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;
use tracing::warn;

/// Spawn a pump over `reader`. Each non-blank line arrives without its line
/// ending; the channel closes at EOF or on a read error.
pub(crate) fn lines<R>(reader: R) -> mpsc::UnboundedReceiver<String>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim_end();
                    if !trimmed.is_empty() && tx.send(trimmed.to_string()).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    warn!("line pump read failed: {e}");
                    break;
                }
            }
        }
    });
    rx
}
