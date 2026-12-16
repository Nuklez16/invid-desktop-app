//! Setup's window. See `Engine` in lib.rs for what it calls.
use crate::{Engine, Task};
use std::sync::Arc;

/// Shows the window for `task` until it closes; returns the exit code: 0
/// once the work is done, 1 when the person cancelled, the engine's
/// `Stop::code` when it failed. An update closes by itself on success.
/// `Err` means no window could be opened and nothing was started, so the
/// caller can do an update without one.
pub fn run(_task: Task, _engine: Arc<dyn Engine>) -> Result<i32, String> {
    Err("not written yet".into())
}
