//! Optional agent-reported plans. Dependencies describe the plan and do not schedule work.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

const MAX_STEPS: usize = 32;
const MAX_ID_BYTES: usize = 64;
const MAX_NAME_BYTES: usize = 160;

/// One plan revision. An empty plan clears the current view, not the history.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    pub(crate) steps: Vec<Step>,
}

/// A named step. Preserve its ID when the name or dependencies change.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Step {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) depends_on: Vec<String>,
}

impl Plan {
    /// Reject ambiguous or cyclic dependencies without reordering the reported steps.
    ///
    /// # Errors
    ///
    /// Returns an error if the plan exceeds its limits or its IDs or dependencies are invalid.
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.steps.len() <= MAX_STEPS,
            "a plan can contain at most {MAX_STEPS} steps"
        );
        let mut indices = HashMap::with_capacity(self.steps.len());
        for (index, step) in self.steps.iter().enumerate() {
            validate_id(&step.id)?;
            ensure!(
                !step.name.trim().is_empty()
                    && step.name.len() <= MAX_NAME_BYTES
                    && !step.name.chars().any(char::is_control),
                "step names must be single lines of at most {MAX_NAME_BYTES} bytes"
            );
            ensure!(
                indices.insert(step.id.as_str(), index).is_none(),
                "duplicate step ID: {}",
                step.id
            );
        }

        let mut dependents = vec![Vec::new(); self.steps.len()];
        let mut remaining = Vec::with_capacity(self.steps.len());
        let mut ready = Vec::new();
        for (index, step) in self.steps.iter().enumerate() {
            let mut seen = HashSet::new();
            for dependency in &step.depends_on {
                let Some(&prior) = indices.get(dependency.as_str()) else {
                    bail!("unknown dependency {dependency} for step {}", step.id);
                };
                ensure!(
                    seen.insert(prior),
                    "duplicate dependency {dependency} for step {}",
                    step.id
                );
                dependents[prior].push(index);
            }
            remaining.push(seen.len());
            if seen.is_empty() {
                ready.push(index);
            }
        }

        let mut visited = 0;
        while let Some(index) = ready.pop() {
            visited += 1;
            for &dependent in &dependents[index] {
                remaining[dependent] -= 1;
                if remaining[dependent] == 0 {
                    ready.push(dependent);
                }
            }
        }
        ensure!(
            visited == self.steps.len(),
            "step dependencies contain a cycle"
        );
        Ok(())
    }
}

/// One immutable plan revision associated with the run that reported it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct SavedPlan {
    #[serde(default)]
    pub(crate) revision: i64,
    pub(crate) id: i64,
    pub(crate) run_id: String,
    pub(crate) reported_at: i64,
    pub(crate) plan: Plan,
}

pub(super) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.trim().is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control),
        "step IDs must be nonblank single lines of at most {MAX_ID_BYTES} bytes"
    );
    Ok(())
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StepState {
    Started,
    Done,
    Failed,
    Blocked,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Graph {
    pub(crate) workflow: SavedPlan,
    pub(crate) states: std::collections::BTreeMap<String, StepState>,
}
