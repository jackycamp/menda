//! Wire types: Request, Operation, ResponseBody, Fault, EventPayload, VERSION.

pub(crate) mod client;
mod compat;
pub(crate) mod framing;

use serde::{Deserialize, Serialize};

pub(crate) use crate::core::project::Project;
pub(crate) use crate::core::task::{Task, TaskDraft};
pub(crate) use client::command;
pub(crate) use framing::{read_frame, write_response};

/// Version of the IPC protocol that the client and the desktop must share.
pub const VERSION: u32 = 13;
pub(crate) const MAX_REQUEST: usize = 64 * 1024;
pub(crate) const MAX_RESPONSE: usize = 1024 * 1024;
pub(crate) const EVENT_BATCH: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) database_id: String,
    pub(crate) sequence: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) project: Project,
    pub(crate) todo: Task,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) sequence: i64,
    pub(crate) id: String,
    #[serde(rename = "workstream_id")]
    pub(crate) task_id: Option<String>,
    pub(crate) event_type: String,
    pub(crate) timestamp: i64,
    pub(crate) payload: EventPayload,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub(crate) enum EventPayload {
    Layout {
        placement: crate::core::geom::Placement,
    },
    Deleted {
        deleted_todo_id: String,
    },
    Task(Box<Change>),
    Project {
        project: Project,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    ReportTask {
        execution_id: String,
        report: crate::core::task::report::Report,
    },
    MarkReplyRead {
        id: String,
        token: i64,
    },
    SessionEvent {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        turn_complete: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider_session_id: Option<String>,
        #[serde(default)]
        observed_at: Option<i64>,
        execution_id: String,
        state: Option<crate::core::exec::Attention>,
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
        provider: crate::core::agent::Provider,
    },
    GetLayout,
    GetMapView,
    // Not a mutation: it records no event or receipt, subscribers do not need it,
    // and a resent request writes the same rows again.
    SaveMapView {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<crate::core::geom::MapView>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<crate::core::geom::WindowState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_menu: Option<crate::core::geom::TaskMenuState>,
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
    GetConfig,
    RegisterProject {
        repo_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hex: Option<crate::core::geom::HexCell>,
    },
    Ping,
    CreateTodo {
        draft: TaskDraft,
    },
    CreateTaskFromSession {
        execution_id: String,
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        objective: String,
    },
    CreateTerritoryTask {
        project_id: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        objective: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hex: Option<crate::core::geom::HexCell>,
    },
    DeleteTodo {
        id: String,
        expected_revision: i64,
    },
    PurgeTodo {
        id: String,
        expected_revision: i64,
    },
    UpdateTodo {
        id: String,
        expected_revision: i64,
        draft: TaskDraft,
    },
    RenameTodo {
        id: String,
        expected_revision: i64,
        title: String,
    },
    MoveTask {
        id: String,
        // The hex that the client shows. Another saved hex means that a different change came first.
        from: crate::core::geom::HexCell,
        to: crate::core::geom::HexCell,
    },
    SetTaskStatus {
        id: String,
        expected_revision: i64,
        status: Option<crate::core::task::ManualStatus>,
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
}

impl Operation {
    pub(crate) fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::SessionEvent { .. }
                | Self::MarkReplyRead { .. }
                | Self::StartInteractive { .. }
                | Self::InteractiveStarted { .. }
                | Self::InteractiveExited { .. }
                | Self::ReportTask { .. }
                | Self::CreateTodo { .. }
                | Self::CreateTaskFromSession { .. }
                | Self::CreateTerritoryTask { .. }
                | Self::UpdateTodo { .. }
                | Self::RenameTodo { .. }
                | Self::MoveTask { .. }
                | Self::SetTaskStatus { .. }
                | Self::DeleteTodo { .. }
                | Self::PurgeTodo { .. }
                | Self::RegisterProject { .. }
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
                    "protocol {} is unsupported; Menda requires {VERSION}",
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
    version: u32,
    request_id: String,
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ResponseBody {
    SessionEventIgnored,
    InteractiveLaunch {
        provider: crate::core::agent::Provider,
        execution_id: String,
        session_id: Option<String>,
        directory: std::path::PathBuf,
        command: std::path::PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    Placements {
        placements: Vec<crate::core::geom::Placement>,
    },
    MapView {
        view: Option<crate::core::geom::MapView>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<crate::core::geom::WindowState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_menu: Option<crate::core::geom::TaskMenuState>,
    },
    TaskOutputs {
        outputs: Vec<crate::core::task::output::SavedOutput>,
        next: Option<i64>,
    },
    TaskOutput {
        output: crate::core::task::output::SavedOutput,
    },
    TaskPlan {
        graph: Option<crate::core::task::plan::Graph>,
    },
    TaskWorkflows {
        workflows: Vec<crate::core::task::plan::SavedPlan>,
        next: Option<i64>,
    },
    Executions {
        id: String,
        #[serde(serialize_with = "compat::executions")]
        executions: Vec<crate::core::exec::Execution>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    Execution {
        #[serde(serialize_with = "compat::execution")]
        execution: Box<crate::core::exec::Execution>,
    },
    Deleted {
        deleted_todo_id: String,
        cursor: Cursor,
    },
    Config {
        #[serde(serialize_with = "compat::config")]
        config: Box<crate::config::Config>,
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
    },
    Mutation {
        change: Box<Change>,
        cursor: Cursor,
    },
    Moved {
        placement: crate::core::geom::Placement,
        cursor: Cursor,
    },
    #[serde(rename = "todo")]
    Task {
        todo: Box<Task>,
    },
    #[serde(rename = "todos")]
    Tasks {
        todos: Vec<Task>,
    },
    Projects {
        projects: Vec<Project>,
    },
    Snapshot {
        placements: Vec<crate::core::geom::Placement>,
        projects: Vec<Project>,
        todos: Vec<Task>,
        cursor: Cursor,
    },
    Events {
        events: Vec<Event>,
        cursor: Cursor,
        more: bool,
    },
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

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Fault {}

impl From<Fault> for ResponseBody {
    fn from(value: Fault) -> Self {
        Self::Error {
            code: value.code,
            message: value.message,
        }
    }
}

impl From<serde_json::Error> for Fault {
    fn from(error: serde_json::Error) -> Self {
        Self::new("encoding_error", error.to_string())
    }
}
