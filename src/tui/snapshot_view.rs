//! One bounded retained review page, fenced by task, snapshot and request offset.
use crate::core::snapshot::Page;
use crate::ipc::Todo;
#[derive(Debug, Default)]
pub(super) struct View {
    pending: Option<(String, String, u64)>,
    page: Option<(String, Page)>,
}
pub(super) fn snapshot(task: &Todo) -> Option<&str> {
    let p = task.production.as_ref()?;
    p.approved_snapshot
        .as_deref()
        .or(p.pending_snapshot.as_deref())
        .or(p.review_snapshot.as_deref())
}
impl View {
    pub(super) fn requested(&mut self, task: &str, snapshot: &str, offset: u64) {
        self.pending = Some((task.into(), snapshot.into(), offset));
    }
    pub(super) fn accept(&mut self, selected: Option<(&str, &str)>, task: String, page: Page) {
        if self.pending.as_ref() != Some(&(task.clone(), page.snapshot_id.clone(), page.offset)) {
            return;
        }
        self.pending = None;
        if selected != Some((task.as_str(), page.snapshot_id.as_str()))
            || page.next_offset < page.offset
            || page.next_offset - page.offset > 16384
            || page.text.len() > 16384
        {
            return;
        }
        self.page = Some((task, page));
    }
    pub(super) fn page(&self, task: &Todo) -> Option<&Page> {
        let id = snapshot(task)?;
        self.page
            .as_ref()
            .filter(|(owner, page)| owner == &task.id && page.snapshot_id == id)
            .map(|(_, page)| page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id: &str, snapshot: &str) -> Todo {
        serde_json::from_value(serde_json::json!({"id":id,"project_id":"project","title":"Task","objective":"Objective","acceptance":"Tests pass","status":"needs_review","revision":1,"created_at":1,"updated_at":1,"production":{"initial_snapshot":"initial","pending_snapshot":snapshot,"approved_snapshot":null,"review_snapshot":snapshot,"review_fingerprint":null,"cancellation_requested":false,"sessions":[]}})).expect("presentation fixture")
    }
    fn page(id: &str, offset: u64) -> Page {
        Page {
            snapshot_id: id.into(),
            offset,
            next_offset: offset + 4,
            eof: false,
            text: "page".into(),
        }
    }
    #[test]
    fn delayed_pages_cannot_move_between_tasks_or_snapshot_revisions() {
        let mut view = View::default();
        let first = task("first", "snapshot-one");
        let second = task("second", "snapshot-two");
        view.requested("first", "snapshot-one", 0);
        view.accept(
            Some(("first", "snapshot-one")),
            "first".into(),
            page("snapshot-one", 0),
        );
        assert!(view.page(&first).is_some());
        assert!(view.page(&second).is_none());
        view.requested("second", "snapshot-two", 0);
        view.accept(
            Some(("second", "snapshot-two")),
            "first".into(),
            page("snapshot-one", 0),
        );
        assert!(view.page(&second).is_none());
        view.accept(
            Some(("second", "snapshot-two")),
            "second".into(),
            page("snapshot-two", 0),
        );
        assert!(view.page(&second).is_some());
        let renewed = task("second", "snapshot-three");
        assert!(
            view.page(&renewed).is_none(),
            "old page cannot authorize a renewed snapshot"
        );
    }
    #[test]
    fn review_pages_must_match_the_requested_cursor_and_bound() {
        let mut view = View::default();
        let task = task("task", "snapshot");
        view.requested("task", "snapshot", 0);
        view.accept(
            Some(("task", "snapshot")),
            "task".into(),
            page("snapshot", 8),
        );
        assert!(view.page(&task).is_none());
        let mut oversized = page("snapshot", 0);
        oversized.next_offset = 16385;
        view.accept(Some(("task", "snapshot")), "task".into(), oversized);
        assert!(view.page(&task).is_none());
        view.requested("task", "snapshot", 0);
        view.accept(
            Some(("task", "snapshot")),
            "task".into(),
            page("snapshot", 0),
        );
        assert_eq!(view.page(&task).expect("bounded page").next_offset, 4);
    }
}
