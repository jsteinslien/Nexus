//! What `update` asks for besides changing state: background work whose
//! result comes back as a message, and effects on the window (focus,
//! scrolling, the clipboard, quitting). The shell (`shell.rs`) runs them.
//!
//! This stands in for the task type of an Elm-style toolkit, so `update`
//! stays a plain function that tests can drive without a window.

use std::future::Future;
use std::pin::Pin;

use super::Message;

/// A text field or editor that can be focused from `update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// The quick-add box of the visible list (Ctrl+N).
    QuickAdd,
    /// The "add a task/feature to this item" box inside the open editor.
    ChildAdd,
    /// The search/filter box of the visible list (Ctrl+F).
    Search,
    /// The palette's query.
    Palette,
    /// The "Set editor command" dialog's field.
    EditorCommand,
    /// The open item's description editor.
    Body,
    /// The read-only source viewer of the Code view.
    Code,
}

/// A scrolled pane whose rows can be brought into view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pane {
    /// The list of the current view (issues, features, roadmap, docs, files).
    List,
    /// The palette's results.
    Palette,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Put text on the clipboard.
    Copy(String),
    Focus(Field),
    FocusNext,
    FocusPrevious,
    /// Scroll `pane` just enough to show the row with this key.
    Reveal(Pane, String),
    /// Scroll `pane` back to the top.
    ScrollTop(Pane),
    /// Scroll the open document to section `index` (see `DocView::sections`).
    DocSection(usize),
    /// Leave the app.
    Exit,
}

pub type BoxFuture = Pin<Box<dyn Future<Output = Message> + Send + 'static>>;

/// Work for the shell. Dropped unpolled in tests, so `update` can be driven
/// synchronously there.
#[must_use]
pub enum Task {
    None,
    Future(BoxFuture),
    Effect(Effect),
    Batch(Vec<Task>),
}

impl Task {
    pub fn none() -> Task {
        Task::None
    }

    /// Runs `future` in the background; its output is mapped to a message.
    pub fn perform<T, F>(future: F, map: impl FnOnce(T) -> Message + Send + 'static) -> Task
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        Task::Future(Box::pin(async move { map(future.await) }))
    }

    pub fn effect(effect: Effect) -> Task {
        Task::Effect(effect)
    }

    pub fn batch(tasks: impl IntoIterator<Item = Task>) -> Task {
        let tasks: Vec<Task> = tasks.into_iter().filter(|t| !matches!(t, Task::None)).collect();
        match tasks.len() {
            0 => Task::None,
            _ => Task::Batch(tasks),
        }
    }

    /// Flattens into futures and effects, in order.
    pub fn into_parts(self) -> (Vec<BoxFuture>, Vec<Effect>) {
        let mut futures = Vec::new();
        let mut effects = Vec::new();
        fn walk(t: Task, futures: &mut Vec<BoxFuture>, effects: &mut Vec<Effect>) {
            match t {
                Task::None => {}
                Task::Future(f) => futures.push(f),
                Task::Effect(e) => effects.push(e),
                Task::Batch(ts) => ts.into_iter().for_each(|t| walk(t, futures, effects)),
            }
        }
        walk(self, &mut futures, &mut effects);
        (futures, effects)
    }

    /// The effects this task asks for (tests).
    #[cfg(test)]
    pub fn effects(self) -> Vec<Effect> {
        self.into_parts().1
    }
}

impl std::fmt::Debug for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Task::None => f.write_str("Task::None"),
            Task::Future(_) => f.write_str("Task::Future"),
            Task::Effect(e) => write!(f, "Task::Effect({e:?})"),
            Task::Batch(ts) => f.debug_list().entries(ts).finish(),
        }
    }
}
