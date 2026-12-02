use serde::{Deserialize, Serialize};

pub(crate) const VERSION: u32 = 10;
/// Bound incoming JSON frames independently of socket buffering.
pub(crate) const MAX_REQUEST: usize = 64 * 1024;
pub(crate) const MAX_RESPONSE: usize = 1024 * 1024;
pub(crate) const EVENT_BATCH: usize = 64;

pub(crate) use crate::core::models::{Project, Todo, TodoDraft, TodoStatus};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) database_id: String,
    pub(crate) sequence: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) project: Project,
    pub(crate) todo: Todo,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) sequence: i64,
    pub(crate) id: String,
    pub(crate) workstream_id: Option<String>,
    pub(crate) event_type: String,
    pub(crate) timestamp: i64,
    pub(crate) payload: EventPayload,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub(crate) enum EventPayload {
    Layout {
        placement: crate::core::layout::Placement,
    },
    Deleted {
        deleted_todo_id: String,
    },
    Todo(Box<Change>),
    Project {
        project: Project,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    ReportTask {
        execution_id: String,
        report: crate::core::task_report::Report,
    },
    SessionEvent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_session_id: Option<String>,
        #[serde(default)]
        observed_at: Option<i64>,
        execution_id: String,
        state: Option<crate::core::execution::Attention>,
    },
    InteractiveStarted {
        execution_id: String,
        pid: u32,
    },
    InteractiveExited {
        execution_id: String,
        exit_code: Option<i32>,
    },
    StartInteractive {
        #[serde(default)]
        parent_execution_id: Option<String>,
        owner_pid: u32,
        id: String,
        provider: crate::core::settings::Provider,
    },
    GetLayout,
    MoveLayout {
        target: crate::core::layout::Target,
        expected_revision: i64,
        x: i32,
        y: i32,
    },
    ReadPreview {
        id: String,
        execution_id: String,
    },
    #[cfg(test)]
    PrepareLegacyFixture {
        id: String,
        expected_revision: i64,
    },
    StartFixture {
        id: String,
        expected_revision: i64,
        #[serde(default)]
        scenario: crate::core::execution::FixtureScenario,
    },
    Cancel {
        id: String,
        expected_revision: i64,
    },
    GetExecutions {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    GetExecution {
        id: String,
        execution_id: String,
    },
    ReadLog {
        execution_id: String,
        stream: crate::core::execution::LogStream,
        offset: u64,
        limit: u32,
    },
    Run {
        id: String,
        expected_revision: i64,
        prompt: String,
    },
    Stop {
        id: String,
        execution_id: String,
    },
    /// Clears a run whose stop Menda could not prove. The daemon checks the recorded
    /// process group and cleans the workspace before it saves the change.
    ResetRun {
        id: String,
        execution_id: String,
    },
    GetTaskOutputs {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    GetTaskOutput {
        id: String,
        output_id: i64,
    },
    GetTaskPlan {
        id: String,
    },
    GetTaskWorkflows {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    GetRunSession {
        id: String,
        execution_id: String,
    },
    GetConfig,
    RegisterProject {
        repo_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hex: Option<crate::core::layout::HexCell>,
    },
    Ping,
    CreateTodo {
        draft: TodoDraft,
    },
    CreateTerritoryTask {
        project_id: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        objective: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hex: Option<crate::core::layout::HexCell>,
    },
    DeleteTodo {
        id: String,
        expected_revision: i64,
    },
    UpdateTodo {
        id: String,
        expected_revision: i64,
        draft: TodoDraft,
    },
    RenameTodo {
        id: String,
        expected_revision: i64,
        title: String,
    },
    ListProjects,
    ListTodos,
    GetTodo {
        id: String,
    },
    Snapshot,
    Subscribe {
        after: Option<Cursor>,
    },
    Shutdown,
}

impl Operation {
    pub(crate) fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::SessionEvent { .. }
                | Self::StartInteractive { .. }
                | Self::InteractiveStarted { .. }
                | Self::InteractiveExited { .. }
                | Self::ReportTask { .. }
                | Self::MoveLayout { .. }
                | Self::StartFixture { .. }
                | Self::Cancel { .. }
                | Self::CreateTodo { .. }
                | Self::CreateTerritoryTask { .. }
                | Self::UpdateTodo { .. }
                | Self::RenameTodo { .. }
                | Self::DeleteTodo { .. }
                | Self::RegisterProject { .. }
                | Self::Run { .. }
                | Self::Stop { .. }
                | Self::ResetRun { .. }
        )
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Request {
    pub(crate) version: u32,
    pub(crate) request_id: String,
    #[serde(flatten)]
    pub(crate) operation: Operation,
}

impl Request {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if self.version != VERSION {
            return Err(Fault::new(
                "incompatible_version",
                format!(
                    "protocol {} is unsupported; this daemon requires {VERSION}",
                    self.version
                ),
            ));
        }
        if self.request_id.is_empty()
            || self.request_id.len() > 128
            || self.request_id.chars().any(char::is_control)
        {
            return Err(Fault::new(
                "invalid_request_id",
                "request_id must be 1 to 128 bytes without control characters",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Response {
    pub(crate) version: u32,
    pub(crate) request_id: String,
    #[serde(flatten)]
    pub(crate) body: ResponseBody,
}

impl Response {
    pub(crate) fn new(request_id: String, body: ResponseBody) -> Self {
        Self {
            version: VERSION,
            request_id,
            body,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ResponseBody {
    SessionEventIgnored,
    InteractiveLaunch {
        provider: crate::core::settings::Provider,
        execution_id: String,
        session_id: Option<String>,
        directory: std::path::PathBuf,
        command: std::path::PathBuf,
    },
    Placements {
        placements: Vec<crate::core::layout::Placement>,
    },
    Layout {
        placement: crate::core::layout::Placement,
        cursor: Cursor,
    },
    Preview {
        preview: crate::core::preview::Preview,
    },
    TaskOutputs {
        outputs: Vec<crate::core::task_output::SavedOutput>,
        next: Option<i64>,
    },
    TaskOutput {
        output: crate::core::task_output::SavedOutput,
    },
    TaskPlan {
        graph: Option<crate::core::task_plan::Graph>,
    },
    TaskWorkflows {
        workflows: Vec<crate::core::task_plan::SavedPlan>,
        next: Option<i64>,
    },
    RunSession {
        provider: crate::core::settings::Provider,
        session_id: String,
        directory: std::path::PathBuf,
        executable: std::path::PathBuf,
    },
    Executions {
        id: String,
        executions: Vec<crate::core::execution::Execution>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    Execution {
        execution: Box<crate::core::execution::Execution>,
    },
    Log {
        execution_id: String,
        stream: crate::core::execution::LogStream,
        offset: u64,
        next_offset: u64,
        text: String,
    },
    Deleted {
        deleted_todo_id: String,
        cursor: Cursor,
    },
    Config {
        config: Box<crate::config::Config>,
        // Keep the established layout capability names.
        #[serde(default)]
        kitty_hex_layout: bool,
        #[serde(default)]
        kitty_project_placement: bool,
        #[serde(default)]
        desktop_task_placement: bool,
        #[serde(default)]
        desktop_task_titles: bool,
    },
    Project {
        project: Box<Project>,
        cursor: Cursor,
    },
    Pong {
        pid: u32,
        mode: crate::core::models::ExecutionMode,
    },
    Mutation {
        change: Box<Change>,
        cursor: Cursor,
    },
    Todo {
        todo: Box<Todo>,
    },
    Todos {
        todos: Vec<Todo>,
    },
    Projects {
        projects: Vec<Project>,
    },
    Snapshot {
        placements: Vec<crate::core::layout::Placement>,
        projects: Vec<Project>,
        todos: Vec<Todo>,
        cursor: Cursor,
    },
    Events {
        events: Vec<Event>,
        cursor: Cursor,
        more: bool,
    },
    Stopping,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Fault {
    pub(crate) code: String,
    pub(crate) message: String,
}

impl Fault {
    pub(crate) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<Fault> for ResponseBody {
    fn from(value: Fault) -> Self {
        Self::Error {
            code: value.code,
            message: value.message,
        }
    }
}

impl From<rusqlite::Error> for Fault {
    fn from(error: rusqlite::Error) -> Self {
        Self::new("storage_error", error.to_string())
    }
}

impl From<serde_json::Error> for Fault {
    fn from(error: serde_json::Error) -> Self {
        Self::new("encoding_error", error.to_string())
    }
}
