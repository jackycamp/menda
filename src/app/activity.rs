//! Status labels and details for tasks on the map.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Idle,
    Queued,
    Running,
    Waiting,
    Blocked,
    Failed,
    Completed,
    Cancelling,
    Stopped,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Waiting => "Waiting on you",
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
            Self::Completed => "Completed",
            Self::Cancelling => "Cancelling",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Activity {
    pub kind: Kind,
    pub detail: Option<String>,
}

impl Activity {
    pub fn demo(kind: Kind) -> Self {
        let detail = match kind {
            Kind::Blocked => Some("A required dependency is unavailable."),
            Kind::Failed => Some("The last verification command failed."),
            Kind::Waiting => Some("Which approach should this task use?"),
            _ => None,
        };
        Self::new(kind, detail)
    }

    fn new(kind: Kind, detail: Option<&str>) -> Self {
        Self {
            kind,
            detail: detail.map(str::to_owned),
        }
    }
}
