//! Runs operations off the UI thread, so a slow one (a sign-in waiting on
//! the browser) never freezes the window. Each call gets its own thread
//! rather than one shared worker, so a slow call doesn't hold up the poll.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::Context;
use serde_json::Value;
use studio_core::{ops, project::Via};

/// What runs an operation. The window's is [`window`]; tests pass their own.
pub type Dispatch = fn(&str, &Value) -> Result<Value, String>;

/// The core table, recorded as coming from the window.
pub fn window(name: &str, args: &Value) -> Result<Value, String> {
    ops::dispatch(name, args, Via::Window)
}

/// An operation's result, addressed to whoever asked for it.
pub struct Reply {
    pub to: &'static str,
    pub result: Result<Value, String>,
}

pub struct Backend {
    ctx: Context,
    dispatch: Dispatch,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
}

impl Backend {
    pub fn new(ctx: Context, dispatch: Dispatch) -> Self {
        let (tx, rx) = channel();
        Self {
            ctx,
            dispatch,
            tx,
            rx,
        }
    }

    /// Starts `op` and returns at once. The reply comes back through
    /// [`Self::replies`], and the window repaints to take it.
    pub fn send(&self, op: &str, args: Value, to: &'static str) {
        let (op, tx, ctx, dispatch) = (
            op.to_string(),
            self.tx.clone(),
            self.ctx.clone(),
            self.dispatch,
        );
        std::thread::spawn(move || {
            // A panic still answers, so the window never waits forever.
            let result = catch_unwind(AssertUnwindSafe(|| dispatch(&op, &args)))
                .unwrap_or_else(|_| Err(format!("{op} crashed")));
            let _ = tx.send(Reply { to, result });
            ctx.request_repaint();
        });
    }

    /// The replies that have come in since the last call.
    pub fn replies(&self) -> Vec<Reply> {
        self.rx.try_iter().collect()
    }
}
