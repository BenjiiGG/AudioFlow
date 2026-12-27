//! A document being edited: undo and redo.

use std::sync::Arc;

use crate::doc::{Clip, Doc};

const MAX_UNDO: usize = 200;

/// A state of the document; `id` tells it apart from any other.
#[derive(Debug, Clone, Default)]
struct State {
    doc: Arc<Doc>,
    id: u64,
}

#[derive(Debug, Default)]
pub struct Editor {
    now: State,
    /// What each step did and the state before it (after it, in `redo`).
    undo: Vec<(String, State)>,
    redo: Vec<(String, State)>,
    next_id: u64,
    saved: u64,
    /// Changes with anything that affects how it looks or sounds.
    version: u64,
    original_len: u64,
}

impl Editor {
    pub fn new(doc: Doc) -> Self {
        Self {
            original_len: doc.len(),
            now: State {
                doc: Arc::new(doc),
                id: 0,
            },
            ..Self::default()
        }
    }

    pub fn doc(&self) -> &Arc<Doc> {
        &self.now.doc
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Length when it was opened.
    pub fn original_len(&self) -> u64 {
        self.original_len
    }

    /// There are edits that have not been exported or saved. Undoing them all
    /// counts as having none.
    pub fn is_modified(&self) -> bool {
        self.now.id != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.now.id;
    }

    /// Applies an edit that can be undone. `name` says what it did.
    pub fn edit(&mut self, name: &str, f: impl FnOnce(&mut Doc)) {
        let mut d = (*self.now.doc).clone();
        f(&mut d);
        self.next_id += 1;
        let new = State {
            doc: Arc::new(d),
            id: self.next_id,
        };
        let old = std::mem::replace(&mut self.now, new);
        self.undo.push((name.into(), old));
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.version += 1;
    }

    /// Silences a track or lets it sound again. It is a way of listening, not an
    /// edit: undoing does not touch it.
    pub fn set_muted(&mut self, track: usize, muted: bool) {
        if let Some(t) = Arc::make_mut(&mut self.now.doc).tracks.get_mut(track) {
            t.muted = muted;
        }
        self.version += 1;
    }

    pub fn undo_name(&self) -> Option<&str> {
        self.undo.last().map(|u| u.0.as_str())
    }

    pub fn redo_name(&self) -> Option<&str> {
        self.redo.last().map(|u| u.0.as_str())
    }

    pub fn undo(&mut self) -> bool {
        self.swap(true)
    }

    pub fn redo(&mut self) -> bool {
        self.swap(false)
    }

    fn swap(&mut self, back: bool) -> bool {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some((name, state)) = from.pop() else {
            return false;
        };
        let old = std::mem::replace(&mut self.now, state);
        let same = |(a, b): (&crate::Track, &crate::Track)| a.muted == b.muted;
        if !self.now.doc.tracks.iter().zip(&old.doc.tracks).all(same) {
            let d = Arc::make_mut(&mut self.now.doc);
            for (new, t) in d.tracks.iter_mut().zip(&old.doc.tracks) {
                new.muted = t.muted;
            }
        }
        to.push((name, old));
        self.version += 1;
        true
    }

    /// Copy that can be pasted here.
    pub fn accepts(&self, clip: &Clip) -> bool {
        clip.len > 0 && clip.rate == self.now.doc.rate
    }
}
