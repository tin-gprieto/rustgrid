use crate::model::Diagram;

/// The number of undo steps a [`History`] keeps.
pub const HISTORY_CAP: usize = 100;

/// A snapshot undo/redo history.
///
/// Every state carries a revision number, unique for the history's lifetime. The saved marker is
/// the revision written last, so the diagram is clean exactly when the current revision is that
/// one — reached by undo/redo or not — and stays dirty once the saved snapshot is dropped by the
/// cap or by a new edit after an undo.
#[derive(Debug, Clone)]
pub struct History {
    undo: Vec<(Diagram, u64)>,
    redo: Vec<(Diagram, u64)>,
    cap: usize,
    saved_marker: Option<u64>,
    revision: u64,
    next_revision: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    /// An empty history whose current state counts as saved.
    pub fn new() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            cap: HISTORY_CAP,
            saved_marker: Some(0),
            revision: 0,
            next_revision: 1,
        }
    }

    /// Records the state an edit started from. Clears the redo branch.
    pub fn record(&mut self, before: Diagram) {
        self.undo.push((before, self.revision));
        if self.undo.len() > self.cap {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.next_revision;
        self.next_revision += 1;
    }

    /// Steps back: stores `current` for redo and returns the previous state.
    pub fn undo(&mut self, current: Diagram) -> Option<Diagram> {
        let (previous, revision) = self.undo.pop()?;
        self.redo.push((current, self.revision));
        self.revision = revision;
        Some(previous)
    }

    /// Steps forward again: stores `current` for undo and returns the next state.
    pub fn redo(&mut self, current: Diagram) -> Option<Diagram> {
        let (next, revision) = self.redo.pop()?;
        self.undo.push((current, self.revision));
        self.revision = revision;
        Some(next)
    }

    /// Marks the current state as the saved one.
    pub fn mark_saved(&mut self) {
        self.saved_marker = Some(self.revision);
    }

    /// Whether the current state differs from the saved one.
    pub fn is_dirty(&self) -> bool {
        self.saved_marker != Some(self.revision)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Origin;

    fn state(name: &str) -> Diagram {
        Diagram::new(name, Origin::Free)
    }

    #[test]
    fn undo_and_redo_walk_the_snapshots() {
        let mut history = History::new();
        assert!(!history.can_undo() && !history.can_redo());

        // a -> b -> c
        history.record(state("a"));
        history.record(state("b"));
        let current = state("c");
        assert!(history.can_undo());

        let current = history.undo(current).unwrap();
        assert_eq!(current.name, "b");
        let current = history.undo(current).unwrap();
        assert_eq!(current.name, "a");
        assert!(!history.can_undo());
        assert!(history.undo(current.clone()).is_none());
        assert!(history.can_redo());

        let current = history.redo(current).unwrap();
        assert_eq!(current.name, "b");
        let current = history.redo(current).unwrap();
        assert_eq!(current.name, "c");
        assert!(!history.can_redo());
        assert!(history.redo(current).is_none());
    }

    #[test]
    fn a_new_edit_discards_the_redo_branch() {
        let mut history = History::new();
        history.record(state("a"));
        let current = history.undo(state("b")).unwrap();
        assert!(history.can_redo());

        history.record(current);
        assert!(!history.can_redo());
        let current = history.undo(state("c")).unwrap();
        assert_eq!(current.name, "a");
    }

    #[test]
    fn keeps_at_most_the_cap() {
        let mut history = History::new();
        for index in 0..HISTORY_CAP + 20 {
            history.record(state(&index.to_string()));
        }
        let mut current = state("last");
        let mut steps = 0;
        while let Some(previous) = history.undo(current.clone()) {
            current = previous;
            steps += 1;
        }
        assert_eq!(steps, HISTORY_CAP);
        // The oldest snapshots were dropped.
        assert_eq!(current.name, "20");
    }

    #[test]
    fn the_saved_marker_makes_the_diagram_clean() {
        let mut history = History::new();
        assert!(!history.is_dirty());

        history.record(state("a"));
        assert!(history.is_dirty());
        history.mark_saved();
        assert!(!history.is_dirty());

        // Undoing past the save is dirty, redoing back to it is clean again.
        let current = history.undo(state("b")).unwrap();
        assert!(history.is_dirty());
        let current = history.redo(current).unwrap();
        assert!(!history.is_dirty());

        // An edit after an undo makes the saved state unreachable.
        let current = history.undo(current).unwrap();
        history.record(current);
        assert!(history.is_dirty());
    }

    #[test]
    fn a_dropped_saved_state_stays_dirty() {
        let mut history = History::new();
        history.mark_saved();
        for index in 0..HISTORY_CAP + 1 {
            history.record(state(&index.to_string()));
        }
        let mut current = state("last");
        while let Some(previous) = history.undo(current.clone()) {
            current = previous;
        }
        assert!(history.is_dirty());
    }
}
