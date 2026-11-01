use serde::{Deserialize, Serialize};

pub(crate) const VERSION: u32 = 3;
/// Bound incoming JSON frames independently of socket buffering.
pub(crate) const MAX_REQUEST: usize = 64 * 1024;
pub(crate) const MAX_RESPONSE: usize = 1024 * 1024;
pub(crate) const EVENT_BATCH: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_branch: Option<String>,
    pub(crate) repo_path: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    #[serde(default)]
    pub(crate) acceptance: String,
}

impl TodoDraft {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if self.repo_path.trim().is_empty() || !std::path::Path::new(&self.repo_path).is_absolute()
        {
            return Err(Fault::new(
                "validation",
                "repo_path must be an absolute repository path; Git validation is deferred",
            ));
        }
        if self.title.trim().is_empty() || self.objective.trim().is_empty() {
            return Err(Fault::new("validation", "title and objective are required"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Project {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) registration: Option<crate::git::Registration>,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) repo_path: String,
    pub(crate) created_at: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Todo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) planned: Option<crate::config::Planned>,
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) title: String,
    pub(crate) objective: String,
    pub(crate) acceptance: String,
    pub(crate) status: TodoStatus,
    pub(crate) revision: i64,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

// Execution states are introduced with the workflow; task 02 only stores Todos.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoStatus {
    Todo,
}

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
    Deleted { deleted_todo_id: String },
    Todo(Box<Change>),
    Project { project: Project },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    GetConfig,
    RegisterProject {
        repo_path: String,
    },
    Ping,
    CreateTodo {
        draft: TodoDraft,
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
            Self::CreateTodo { .. }
                | Self::UpdateTodo { .. }
                | Self::DeleteTodo { .. }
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
    Deleted {
        deleted_todo_id: String,
        cursor: Cursor,
    },
    Config {
        config: Box<crate::config::Config>,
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
