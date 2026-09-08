//! The chat log and its input line.
//!
//! Chat is an overlay rather than a screen: the world keeps rendering and the
//! game keeps running behind it. What it does take is the keyboard, so while it
//! is open the player stops walking and the mouse is released.

use std::time::{Duration, Instant};

/// How long a line stays visible once chat is closed.
const LINE_LIFETIME: Duration = Duration::from_secs(12);
/// Lines kept in the log. Older ones are dropped.
const HISTORY_LIMIT: usize = 120;
/// How many previously sent lines can be recalled with the arrow keys.
const RECALL_LIMIT: usize = 40;

/// Who a line came from, which is all the styling needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Something the player typed.
    Player,
    /// A reply from a command.
    Reply,
    /// Something went wrong.
    Error,
    /// A note from the engine or the server.
    System,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub text: String,
    pub source: Source,
    pub at: Instant,
}

#[derive(Debug)]
pub struct Chat {
    /// Whether the input line is taking the keyboard.
    pub open: bool,
    /// What is being typed.
    pub input: String,
    /// Set for one frame after opening, so the text field can take focus.
    pub focus_requested: bool,
    lines: Vec<Line>,
    /// Previously sent lines, newest last, for the arrow keys.
    recall: Vec<String>,
    /// How far back the arrow keys have walked, `None` when at the live input.
    recall_index: Option<usize>,
}

impl Default for Chat {
    fn default() -> Self {
        Self::new()
    }
}

impl Chat {
    pub fn new() -> Self {
        Self {
            open: false,
            input: String::new(),
            focus_requested: false,
            lines: Vec::new(),
            recall: Vec::new(),
            recall_index: None,
        }
    }

    /// Open the input, optionally with something already typed.
    ///
    /// The `/` key opens chat with the slash already there, which is how a
    /// player expects to start a command.
    pub fn open_with(&mut self, prefill: &str) {
        self.open = true;
        self.focus_requested = true;
        self.input.clear();
        self.input.push_str(prefill);
        self.recall_index = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.input.clear();
        self.recall_index = None;
    }

    pub fn push(&mut self, source: Source, text: impl Into<String>) {
        self.lines.push(Line {
            text: text.into(),
            source,
            at: Instant::now(),
        });
        if self.lines.len() > HISTORY_LIMIT {
            let excess = self.lines.len() - HISTORY_LIMIT;
            self.lines.drain(0..excess);
        }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.push(Source::Reply, text);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(Source::Error, text);
    }

    pub fn system(&mut self, text: impl Into<String>) {
        self.push(Source::System, text);
    }

    /// Take what was typed, remembering it for the arrow keys.
    pub fn submit(&mut self) -> Option<String> {
        let text = self.input.trim().to_string();
        self.input.clear();
        self.recall_index = None;
        if text.is_empty() {
            return None;
        }
        // Repeating the same line twice in a row is noise in the recall list.
        if self.recall.last().map(String::as_str) != Some(text.as_str()) {
            self.recall.push(text.clone());
            if self.recall.len() > RECALL_LIMIT {
                self.recall.remove(0);
            }
        }
        Some(text)
    }

    /// Step back through what was sent before. Up is older, down is newer.
    pub fn recall(&mut self, back: bool) {
        if self.recall.is_empty() {
            return;
        }
        let last = self.recall.len() - 1;
        self.recall_index = match (self.recall_index, back) {
            (None, true) => Some(last),
            (None, false) => None,
            (Some(0), true) => Some(0),
            (Some(index), true) => Some(index - 1),
            (Some(index), false) if index >= last => None,
            (Some(index), false) => Some(index + 1),
        };
        self.input = match self.recall_index {
            Some(index) => self.recall[index].clone(),
            None => String::new(),
        };
    }

    /// Lines worth drawing right now.
    ///
    /// With chat open the whole log is available to scroll; closed, only recent
    /// lines show, so the HUD goes quiet again on its own.
    pub fn visible(&self) -> impl Iterator<Item = &Line> {
        let open = self.open;
        self.lines
            .iter()
            .filter(move |line| open || line.at.elapsed() < LINE_LIFETIME)
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submitting_trims_and_ignores_blank_lines() {
        let mut chat = Chat::new();
        chat.input = "   ".to_string();
        assert_eq!(chat.submit(), None);
        chat.input = "  /help  ".to_string();
        assert_eq!(chat.submit().as_deref(), Some("/help"));
        assert!(chat.input.is_empty());
    }

    #[test]
    fn the_arrow_keys_walk_the_history_and_come_back_to_empty() {
        let mut chat = Chat::new();
        for line in ["/one", "/two", "/three"] {
            chat.input = line.to_string();
            chat.submit();
        }
        chat.recall(true);
        assert_eq!(chat.input, "/three");
        chat.recall(true);
        assert_eq!(chat.input, "/two");
        chat.recall(false);
        assert_eq!(chat.input, "/three");
        chat.recall(false);
        assert_eq!(chat.input, "", "walking past the newest clears the line");
        chat.recall(false);
        assert_eq!(chat.input, "", "and stays cleared");
    }

    #[test]
    fn a_repeated_line_is_only_remembered_once() {
        let mut chat = Chat::new();
        for _ in 0..3 {
            chat.input = "/tps".to_string();
            chat.submit();
        }
        chat.recall(true);
        assert_eq!(chat.input, "/tps");
        chat.recall(true);
        assert_eq!(chat.input, "/tps", "there is only one entry to walk back to");
    }

    #[test]
    fn closed_chat_forgets_old_lines_but_keeps_them_while_open() {
        let mut chat = Chat::new();
        chat.say("old news");
        // Backdate the line past its lifetime.
        chat.lines[0].at = Instant::now() - LINE_LIFETIME - Duration::from_secs(1);
        assert_eq!(chat.visible().count(), 0, "the HUD goes quiet on its own");
        chat.open = true;
        assert_eq!(chat.visible().count(), 1, "the log is all there once opened");
    }

    #[test]
    fn the_log_does_not_grow_without_bound() {
        let mut chat = Chat::new();
        for i in 0..(HISTORY_LIMIT + 50) {
            chat.say(format!("line {i}"));
        }
        assert_eq!(chat.lines.len(), HISTORY_LIMIT);
        assert_eq!(chat.lines[0].text, "line 50", "the oldest lines are dropped");
    }
}
