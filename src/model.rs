//! Data needed to display fixtures; no execution or persistence semantics.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Todo,
    Queued,
    Running,
    Paused,
    NeedsReview,
    Blocked,
    Completed,
    Cancelling,
    Cancelled,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::NeedsReview => "Needs review",
            Self::Blocked => "Blocked",
            Self::Completed => "Done",
            Self::Cancelling => "Cancelling",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) repo: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) acceptance: String,
}

impl Draft {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.repo.trim().is_empty() {
            return Err("Repository path is required.");
        }
        if self.title.trim().is_empty() {
            return Err("Title is required.");
        }
        if self.objective.trim().is_empty() {
            return Err("Objective is required.");
        }
        Ok(())
    }
}

pub(crate) const STEPS: [&str; 6] = [
    "Plan",
    "Implement",
    "Review",
    "Assess findings",
    "Human approval",
    "Completion",
];

#[derive(Debug)]
pub(crate) struct Task {
    pub(crate) demo_id: String,
    pub(crate) demo_graph: Option<crate::demo::graph::Graph>,
    pub(crate) record: Option<crate::ipc::Todo>,
    pub(crate) draft: Draft,
    pub(crate) status: Status,
    /// Index into the fixed progress list, absent for unstarted Todo tasks.
    pub(crate) step: Option<usize>,
    pub(crate) activity: &'static str,
    pub(crate) agent: &'static str,
    pub(crate) elapsed: String,
    pub(crate) attention: &'static str,
    pub(crate) history: Vec<&'static str>,
}

impl Task {
    pub(crate) fn footprint(&self) -> (f64, f64) {
        if self.record.is_none()
            && let Some(graph) = &self.demo_graph
        {
            return graph.footprint();
        }
        (84.0, 48.0)
    }
    pub(crate) fn key(&self) -> &str {
        self.record
            .as_ref()
            .map(|record| record.id.as_str())
            .unwrap_or(&self.demo_id)
    }
    pub(crate) fn todo(draft: Draft) -> Self {
        Self {
            demo_id: uuid::Uuid::new_v4().to_string(),
            demo_graph: None,
            record: None,
            draft,
            status: Status::Todo,
            step: None,
            activity: "Prepared; not started",
            agent: "None",
            elapsed: "Not started".into(),
            attention: "None",
            history: vec![],
        }
    }
}
