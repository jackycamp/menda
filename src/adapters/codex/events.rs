//! Bounded native JSONL decoding; transport errors cannot become successful role results.
use crate::core::outcomes::{self, Outcome, Verification};
use crate::core::provider::{Contract, NativeResult};
use crate::core::workflow::Step;
use serde::Deserialize;
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub(super) fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Native result/log must be a regular file".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Native result/log exceeded its bound".into());
    }
    Ok(bytes)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    status: Status,
    result: Option<Value>,
    intervention: Option<Intervention>,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Success,
    NeedsIntervention,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intervention {
    reason: String,
    requested_information: String,
    verification: Option<Verification>,
}
fn verification(report: &Verification) -> Result<(), String> {
    report.validate()?;
    for check in &report.checks {
        if check.status == outcomes::CheckStatus::Passed && check.evidence.is_empty() {
            return Err("Passing checks require retained execution evidence".into());
        }
        if check
            .evidence
            .iter()
            .any(|reference| !matches!(reference.as_str(), "stdout.log" | "stderr.log"))
        {
            return Err(
                "Verification references an unrecorded artifact; use stdout.log or stderr.log"
                    .into(),
            );
        }
    }
    Ok(())
}
fn role_result(value: Value, step: Step) -> Result<Outcome, String> {
    super::schema::validate(step, &value)?;
    let envelope: Envelope =
        serde_json::from_value(value).map_err(|e| format!("Invalid role envelope: {e}"))?;
    match (envelope.status, envelope.result, envelope.intervention) {
        (Status::Success, Some(result), None) => {
            let outcome = match step {
                Step::Plan => {
                    Outcome::Plan(serde_json::from_value(result).map_err(|e| e.to_string())?)
                }
                Step::Implement => {
                    Outcome::Implement(serde_json::from_value(result).map_err(|e| e.to_string())?)
                }
                Step::Review => {
                    Outcome::Review(serde_json::from_value(result).map_err(|e| e.to_string())?)
                }
                Step::Assess => {
                    Outcome::Assess(serde_json::from_value(result).map_err(|e| e.to_string())?)
                }
            };
            match &outcome {
                Outcome::Plan(plan)
                    if plan.plan.is_empty()
                        || plan.assignment.trim().is_empty()
                        || plan.acceptance_criteria.is_empty()
                        || plan.verification_requirements.is_empty() =>
                {
                    return Err("Planning output is incomplete".into());
                }
                Outcome::Implement(result) => {
                    if result.summary.trim().is_empty() {
                        return Err("Implementation summary is empty".into());
                    }
                    verification(&result.verification)?;
                }
                Outcome::Review(result) => {
                    verification(&result.verification)?;
                    let mut ids = std::collections::HashSet::new();
                    if result.summary.trim().is_empty()
                        || result.findings.iter().any(|f| {
                            f.id.trim().is_empty()
                                || f.description.trim().is_empty()
                                || !ids.insert(&f.id)
                        })
                    {
                        return Err("Review findings require unique IDs and descriptions".into());
                    }
                    if result.verdict == outcomes::Verdict::Approved && !result.findings.is_empty()
                    {
                        return Err("Approved review contradicts its findings".into());
                    }
                }
                Outcome::Assess(result)
                    if result.reason.trim().is_empty()
                        || result.review_execution_id.trim().is_empty() =>
                {
                    return Err("Assessment requires current review identity and rationale".into());
                }
                _ => {}
            }
            Ok(outcome)
        }
        (Status::NeedsIntervention, None, Some(intervention)) => {
            if intervention.reason.trim().is_empty()
                || intervention.requested_information.trim().is_empty()
            {
                return Err("Intervention requires a reason and request".into());
            }
            if matches!(step, Step::Implement | Step::Review) {
                verification(
                    intervention
                        .verification
                        .as_ref()
                        .ok_or("Intervention requires verification report")?,
                )?;
            }
            Ok(Outcome::NeedsIntervention {
                reason: intervention.reason,
                requested_information: intervention.requested_information,
                verification: intervention.verification,
            })
        }
        _ => Err("Contradictory success/intervention envelope".into()),
    }
}
pub(super) fn validate(artifacts: &Path, contract: &Contract) -> Result<NativeResult, String> {
    decode(
        &read(&artifacts.join("stdout.log"), 8 * 1024 * 1024)?,
        &read(&artifacts.join("native-result.json"), 256 * 1024)?,
        contract,
    )
}
pub(super) fn decode(
    log: &[u8],
    final_bytes: &[u8],
    contract: &Contract,
) -> Result<NativeResult, String> {
    if final_bytes.len() > 32 * 1024 {
        return Err("Native role result exceeds 32 KiB".into());
    }
    if log.len() > 8 * 1024 * 1024 {
        return Err("Native JSONL log exceeds 8 MiB".into());
    }
    let mut session = None;
    let mut started = false;
    let mut completed = false;
    let mut message = None;
    for line in log.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        if line.len() > 256 * 1024 {
            return Err("Native JSONL event exceeds 256 KiB".into());
        }
        let event: Value =
            serde_json::from_slice(line).map_err(|e| format!("Malformed native JSONL: {e}"))?;
        if completed {
            return Err("Native events followed turn completion".into());
        }
        match event
            .get("type")
            .and_then(Value::as_str)
            .ok_or("Native event has no type")?
        {
            "error" | "turn.failed" => {
                let message = event
                    .get("message")
                    .or_else(|| event.pointer("/error/message"))
                    .and_then(Value::as_str)
                    .unwrap_or("native failure; inspect stdout.log");
                return Err(format!(
                    "Codex native failure: {}",
                    message.chars().take(2048).collect::<String>()
                ));
            }
            "thread.started" => {
                let id = event
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .ok_or("Native thread ID missing")?;
                if session.is_some() || uuid::Uuid::parse_str(id).is_err() {
                    return Err("Native thread identity is missing, duplicated or invalid".into());
                }
                session = Some(id.to_owned());
            }
            "turn.started" => {
                if started || session.is_none() {
                    return Err("Invalid native turn start".into());
                }
                started = true;
            }
            "turn.completed" => {
                if !started {
                    return Err("Native turn completed without start".into());
                }
                completed = true;
            }
            "item.completed" if event["item"]["type"] == "agent_message" => {
                if !started {
                    return Err("Native message outside its turn".into());
                }
                message = Some(
                    event["item"]["text"]
                        .as_str()
                        .ok_or("Native agent text missing")?
                        .to_owned(),
                );
            }
            _ => {}
        }
    }
    if !completed {
        return Err("Native turn completion missing".into());
    }
    let session_id = session.ok_or("Native thread ID missing")?;
    if contract
        .requested_session
        .as_ref()
        .is_some_and(|id| id != &session_id)
    {
        return Err("Native resume returned a different session ID".into());
    }
    let value: Value = serde_json::from_slice(final_bytes)
        .map_err(|e| format!("Invalid final native output: {e}"))?;
    let final_message: Value =
        serde_json::from_str(&message.ok_or("Native final agent message missing")?)
            .map_err(|e| format!("Native final message is not JSON: {e}"))?;
    if value != final_message {
        return Err("Native final file and event disagree".into());
    }
    Ok(NativeResult {
        session_id,
        outcome: role_result(value, contract.step)?,
    })
}
