//! A document with its undo and redo: what an app, a provider or an MCP
//! server keeps for each open edit.

use crate::{
    model::Document,
    ops::{Op, apply, apply_all},
};

/// One change that can be undone: what it was called and how to go back
/// (and forward again).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub label: String,
    /// Who made it: "you", an agent's name.
    pub by: String,
    back: Op,
    forth: Op,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editor {
    pub document: Document,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Bumped by every change, undo and redo: a version to compare.
    pub revision: u64,
}

/// How many steps of undo are kept.
const DEPTH: usize = 200;

impl Editor {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            ..Self::default()
        }
    }

    /// Applies `ops` as one step, all or none. `label` names it in the
    /// undo list; without one, the first operation's summary does.
    pub fn apply(&mut self, ops: &[Op], label: Option<&str>, by: &str) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let back = apply_all(&mut self.document, ops)?;
        let forth = Op::Restore {
            tracks: self.document.tracks.clone(),
            markers: self.document.markers.clone(),
            media: self.document.media.clone(),
        };
        let label = match label {
            Some(label) => label.to_owned(),
            None if ops.len() == 1 => ops[0].summary(),
            None => format!("{} and {} more", ops[0].summary(), ops.len() - 1),
        };
        self.undo.push(Step {
            label,
            by: by.to_owned(),
            back,
            forth,
        });
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision += 1;
        Ok(())
    }

    /// Puts the document back as it was before the last step. False when
    /// there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        if apply(&mut self.document, &step.back).is_err() {
            // Restoring cannot fail on a document it came from; should it,
            // keep the step rather than lose it.
            self.undo.push(step);
            return false;
        }
        self.redo.push(step);
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        if apply(&mut self.document, &step.forth).is_err() {
            self.redo.push(step);
            return false;
        }
        self.undo.push(step);
        self.revision += 1;
        true
    }

    /// Replaces the document (a file opened, the user's own JSON), clearing
    /// undo.
    pub fn replace(&mut self, document: Document) {
        self.document = document;
        self.undo.clear();
        self.redo.clear();
        self.revision += 1;
    }

    /// The steps that can be undone, oldest first.
    pub fn history(&self) -> &[Step] {
        &self.undo
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// What Undo would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
}
