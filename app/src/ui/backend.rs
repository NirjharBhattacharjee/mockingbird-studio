//! Runs operations off the UI thread, so a slow one (a sign-in waiting on
//! the browser) never freezes the window. Each call gets its own thread
//! rather than one shared worker, so a slow call doesn't hold up the poll.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::{Context, Id};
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
    pub(super) ctx: Context,
    dispatch: Dispatch,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    /// A page's backend: its calls count in [`Pages::working`] and its
    /// errors go to [`Pages::errors`].
    pages: Option<Arc<Mutex<Pages>>>,
}

/// What the pages' backends share with the window: their errors, for the
/// toasts, and their calls in flight, for "Working…".
#[derive(Default)]
pub struct Pages {
    pub errors: Vec<String>,
    pub working: usize,
}

impl Backend {
    /// Also leaves `dispatch` in `ctx`'s memory, for the pages' own
    /// backends ([`page`]).
    pub fn new(ctx: Context, dispatch: Dispatch) -> Self {
        ctx.data_mut(|d| d.insert_temp(dispatch_id(), dispatch));
        let (tx, rx) = channel();
        Self {
            ctx,
            dispatch,
            tx,
            rx,
            pages: None,
        }
    }

    /// Starts `op` and returns at once. The reply comes back through
    /// [`Self::replies`], and the window repaints to take it.
    pub fn send(&self, op: &str, args: Value, to: &'static str) {
        self.start(op, args, to, true);
    }

    /// [`Self::send`] for a check the window makes by itself (the footer's
    /// OBS check, a page's refresh): it doesn't show "Working…".
    pub fn quiet(&self, op: &str, args: Value, to: &'static str) {
        self.start(op, args, to, false);
    }

    /// [`Self::send`] when the page has just opened, so its first load
    /// shows "Working…"; [`Self::quiet`] for a timed refresh.
    pub fn load(&self, op: &str, args: Value, to: &'static str, opened: bool) {
        self.start(op, args, to, opened);
    }

    fn start(&self, op: &str, args: Value, to: &'static str, counted: bool) {
        let (op, tx, ctx, dispatch, pages) = (
            op.to_string(),
            self.tx.clone(),
            self.ctx.clone(),
            self.dispatch,
            self.pages.clone(),
        );
        if let Some(p) = &pages
            && counted
        {
            p.lock().unwrap().working += 1;
        }
        std::thread::spawn(move || {
            // A panic still answers, so the window never waits forever.
            let result = catch_unwind(AssertUnwindSafe(|| dispatch(&op, &args)))
                .unwrap_or_else(|_| Err(format!("{op} crashed")));
            if let Some(p) = &pages {
                let mut p = p.lock().unwrap();
                p.working -= usize::from(counted);
                if let Err(e) = &result {
                    p.errors.push(e.clone());
                }
            }
            let _ = tx.send(Reply { to, result });
            ctx.request_repaint();
        });
    }

    /// This backend with a channel of its own: the replies to calls already
    /// sent go nowhere, whether they're answers or refusals.
    pub fn fresh(&self) -> Self {
        let (tx, rx) = channel();
        Self {
            ctx: self.ctx.clone(),
            dispatch: self.dispatch,
            tx,
            rx,
            pages: self.pages.clone(),
        }
    }

    /// The replies that have come in since the last call.
    pub fn replies(&self) -> Vec<Reply> {
        self.rx.try_iter().collect()
    }

    /// The next reply, waiting until `end` for it. Blocks the window, so
    /// only for closing it.
    pub fn wait(&self, end: Instant) -> Option<Reply> {
        let left = end.saturating_duration_since(Instant::now());
        self.rx.recv_timeout(left).ok()
    }
}

/// Whether a page opens this pass: it wasn't drawn the pass before.
/// `seen` is the pass it was last drawn on.
pub fn opened(seen: &mut Option<u64>, ctx: &Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    let opened = seen.is_none_or(|s| s + 1 < now);
    *seen = Some(now);
    opened
}

fn dispatch_id() -> Id {
    Id::new("backend dispatch")
}

/// What the pages' backends share with the window, kept in `ctx`'s memory.
pub fn pages(ctx: &Context) -> Arc<Mutex<Pages>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_insert_with::<Arc<Mutex<Pages>>>(
            Id::new("backend pages"),
            Default::default,
        )
        .clone()
    })
}

/// A page's state between frames, with a backend of its own so its replies
/// come back to it and not to the window's poll.
pub struct Page<T> {
    pub backend: Backend,
    pub state: T,
}

/// The page state of type `T` kept in `ctx`'s memory, made on first use.
/// It runs operations with the window's dispatch. A refusal comes back to
/// the page and is also shown as a toast.
pub fn page<T: Default + Send + 'static>(ctx: &Context) -> Arc<Mutex<Page<T>>> {
    let id = Id::new(std::any::type_name::<T>());
    if let Some(p) = ctx.data_mut(|d| d.get_temp(id)) {
        return p;
    }
    let dispatch = ctx
        .data_mut(|d| d.get_temp::<Dispatch>(dispatch_id()))
        .unwrap_or(window);
    let mut backend = Backend::new(ctx.clone(), dispatch);
    backend.pages = Some(pages(ctx));
    let p = Arc::new(Mutex::new(Page {
        backend,
        state: T::default(),
    }));
    ctx.data_mut(|d| d.insert_temp(id, p.clone()));
    p
}
