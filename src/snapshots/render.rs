//! Human review reads retained versions, including staged content hidden by a combined diff.
use super::{Snapshot, blob_bytes};
use crate::core::snapshot::Entry;
use std::collections::BTreeMap;
use std::fmt::Write;
const REPORT_LIMIT: usize = 64 * 1024 * 1024;
fn change(
    text: &mut String,
    label: &str,
    before: &Snapshot,
    left: &[Entry],
    after: &Snapshot,
    right: &[Entry],
) -> Result<(), String> {
    let left: BTreeMap<_, _> = left.iter().map(|e| (e.path.as_str(), e)).collect();
    let right: BTreeMap<_, _> = right.iter().map(|e| (e.path.as_str(), e)).collect();
    let paths: std::collections::BTreeSet<_> = left.keys().chain(right.keys()).copied().collect();
    let _ = writeln!(text, "\n{label}");
    let mut count = 0;
    for path in paths {
        let original = left.get(path).copied();
        let current = right.get(path).copied();
        if original == current {
            continue;
        }
        count += 1;
        let _ = writeln!(
            text,
            "\n{path} | {} → {}",
            original.map(|e| e.mode.as_str()).unwrap_or("absent"),
            current.map(|e| e.mode.as_str()).unwrap_or("deleted")
        );
        for (prefix, snapshot, entry) in [("-", before, original), ("+", after, current)] {
            if let Some(entry) = entry {
                let bytes = blob_bytes(snapshot, &entry.blob)?;
                if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
                    let _ = writeln!(
                        text,
                        "{prefix} binary/symlink bytes: {} | {}",
                        bytes.len(),
                        entry.blob
                    );
                } else {
                    for line in String::from_utf8_lossy(&bytes).split_inclusive('\n') {
                        let _ = write!(text, "{prefix}{line}");
                    }
                    if !bytes.ends_with(b"\n") {
                        text.push('\n');
                    }
                }
            }
        }
        if text.len() > REPORT_LIMIT {
            return Err("Retained review exceeds 64 MiB".into());
        }
    }
    if count == 0 {
        text.push_str("No changes.\n");
    }
    Ok(())
}
pub(super) fn report(snapshot: &Snapshot, initial: &Snapshot) -> Result<String, String> {
    let context = snapshot.context.as_ref().ok_or("Review context missing")?;
    let mut text = format!(
        "Snapshot: {}\n{}\n\nObjective\n{}\n\nAcceptance criteria\n{}\n\nImplementation ({})\n{}\n\nReview ({})\n{}\n\nLead readiness\n{}\n",
        snapshot.id,
        context.title,
        context.objective,
        context.acceptance,
        context.implementation_execution,
        context.implementation.summary,
        context.review_execution,
        context.review.summary,
        context.assessment.reason
    );
    for (label, report) in [
        (
            "Implementation verification (agent report)",
            &context.implementation.verification,
        ),
        (
            "Review verification (agent report)",
            &context.review.verification,
        ),
    ] {
        let _ = writeln!(text, "\n{label}");
        for check in &report.checks {
            let _ = writeln!(
                text,
                "{:?}: {} | cwd {} | exit {:?}\n{}\nEvidence: {}",
                check.status,
                check.command,
                check.working_directory,
                check.exit_code,
                check.reason,
                check.evidence.join(", ")
            );
        }
        for gap in &report.gaps {
            let _ = writeln!(text, "Gap: {gap}");
        }
    }
    for evidence in &context.execution_evidence {
        let _ = writeln!(
            text,
            "\nExecution evidence ({})\n{} | exit {:?}\n{}",
            evidence.execution_id, evidence.command, evidence.exit_code, evidence.output
        );
        if evidence.output_truncated {
            text.push_str("Output excerpt; full output is retained in the execution log.\n");
        }
    }
    for finding in &context.review.findings {
        let _ = writeln!(text, "Finding {}: {}", finding.id, finding.description);
    }
    for dispute in &context.assessment.disputed_findings {
        let _ = writeln!(
            text,
            "Disputed {}: {}",
            dispute.finding_id, dispute.rationale
        );
    }
    change(
        &mut text,
        "Initial staged changes",
        initial,
        &initial.source.base,
        initial,
        &initial.source.index,
    )?;
    change(
        &mut text,
        "Initial working changes",
        initial,
        &initial.source.index,
        initial,
        &initial.source.worktree,
    )?;
    change(
        &mut text,
        "Initial untracked files",
        initial,
        &[],
        initial,
        &initial.source.untracked,
    )?;
    change(
        &mut text,
        "Task committed changes",
        initial,
        &initial.source.committed,
        snapshot,
        &snapshot.source.committed,
    )?;
    change(
        &mut text,
        "Task index changes",
        initial,
        &initial.source.index,
        snapshot,
        &snapshot.source.index,
    )?;
    change(
        &mut text,
        "Task working changes",
        initial,
        &initial.source.worktree,
        snapshot,
        &snapshot.source.worktree,
    )?;
    change(
        &mut text,
        "Task untracked changes",
        initial,
        &initial.source.untracked,
        snapshot,
        &snapshot.source.untracked,
    )?;
    Ok(text)
}
