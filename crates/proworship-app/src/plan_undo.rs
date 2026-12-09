//! Session history for persisted service orders and their templates.

use std::collections::{HashMap, VecDeque};

use proworship_model::{Project, ProjectsFile};

const HISTORY_LIMIT: usize = 50;

pub(super) enum Target {
    Plan(String),
    Template(String),
}

impl Target {
    pub fn get<'a>(&self, file: &'a ProjectsFile) -> Option<&'a Project> {
        match self {
            Self::Plan(id) => file.projects.get(id),
            Self::Template(id) => file.project_templates.get(id),
        }
    }

    pub fn map_mut<'a>(
        &self,
        file: &'a mut ProjectsFile,
    ) -> (&str, &'a mut HashMap<String, Project>) {
        match self {
            Self::Plan(id) => (id, &mut file.projects),
            Self::Template(id) => (id, &mut file.project_templates),
        }
    }
}

pub(super) struct PlanEdit {
    pub label: &'static str,
    pub target: Target,
    pub before: Option<Project>,
    pub after: Option<Project>,
    pub before_selection: Option<usize>,
    pub after_selection: Option<usize>,
}

#[derive(Default)]
pub(super) struct PlanUndo {
    undo: VecDeque<PlanEdit>,
    redo: VecDeque<PlanEdit>,
}

impl PlanUndo {
    pub fn push(&mut self, edit: PlanEdit) {
        if edit.before == edit.after {
            return;
        }
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(edit);
        self.redo.clear();
    }

    /// Move an edit between stacks only once its snapshot is restored successfully.
    pub fn apply<T>(
        &mut self,
        redo: bool,
        restore: impl FnOnce(&PlanEdit) -> anyhow::Result<T>,
    ) -> anyhow::Result<Option<T>> {
        let (source, destination) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(edit) = source.back() else {
            return Ok(None);
        };
        let result = restore(edit)?;
        destination.extend(source.pop_back());
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(label: &'static str, created: i64) -> PlanEdit {
        PlanEdit {
            label,
            target: Target::Plan("sunday".into()),
            before: None,
            after: Some(
                serde_json::from_value(serde_json::json!({
                    "name": "Sunday", "created": created, "parent": "/", "shows": []
                }))
                .unwrap(),
            ),
            before_selection: None,
            after_selection: None,
        }
    }

    #[test]
    fn undoes_and_redoes_in_order() {
        let mut history = PlanUndo::default();
        history.push(edit("First", 0));
        history.push(edit("Second", 1));

        for (redo, expected) in [
            (false, Some("Second")),
            (false, Some("First")),
            (false, None),
            (true, Some("First")),
            (true, Some("Second")),
            (true, None),
        ] {
            assert_eq!(
                history.apply(redo, |edit| Ok(edit.label)).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut history = PlanUndo::default();
        history.push(edit("First", 0));
        history.apply(false, |_| Ok(())).unwrap();
        history.push(edit("New", 1));
        assert_eq!(history.apply(true, |edit| Ok(edit.label)).unwrap(), None);
        assert_eq!(
            history.apply(false, |edit| Ok(edit.label)).unwrap(),
            Some("New")
        );
    }

    #[test]
    fn keeps_the_last_fifty_edits() {
        let mut history = PlanUndo::default();
        for created in 0..55 {
            history.push(edit("Add service", created));
        }
        for created in (5..55).rev() {
            assert_eq!(
                history
                    .apply(false, |edit| Ok(edit.after.as_ref().unwrap().created))
                    .unwrap(),
                Some(created)
            );
        }
        assert_eq!(history.apply(false, |_| Ok(())).unwrap(), None);
    }

    #[test]
    fn failed_restore_preserves_history() {
        let mut history = PlanUndo::default();
        history.push(edit("Add service", 0));
        assert!(history
            .apply::<()>(false, |_| anyhow::bail!("write failed"))
            .is_err());
        assert_eq!(history.apply(true, |_| Ok(())).unwrap(), None);
        assert_eq!(
            history.apply(false, |edit| Ok(edit.label)).unwrap(),
            Some("Add service")
        );
    }
}
