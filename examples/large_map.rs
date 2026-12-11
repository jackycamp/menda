//! Open the large fictional scene with `cargo run --example large_map`.

mod map_window;

use std::collections::HashSet;
use std::path::Path;

use anyhow::Result;
use menda::ui::map::{SceneTask, SceneTerritory, Status, neighbors};

fn main() -> Result<()> {
    map_window::run(|workspace| {
        let seed = u128::from_be_bytes(*uuid::Uuid::new_v4().as_bytes()) as u64;
        scene(workspace, seed)
    })
}

fn scene(workspace: &Path, seed: u64) -> Vec<SceneTerritory> {
    const NAMES: [&str; 20] = [
        "Atlas",
        "Birch",
        "Cairn",
        "Delta",
        "Ember",
        "Fjord",
        "Grove",
        "Harbor",
        "Isle",
        "Juniper",
        "Kestrel",
        "Lagoon",
        "Mesa",
        "Northwind",
        "Orchard",
        "Pine",
        "Quarry",
        "Ridge",
        "Summit",
        "Tern",
    ];
    const EXAMPLES: [Status; 9] = [
        Status::Idle,
        Status::Completed,
        Status::Running,
        Status::Waiting,
        Status::Blocked,
        Status::Failed,
        Status::Queued,
        Status::Cancelling,
        Status::Stopped,
    ];
    let mut territories = Vec::with_capacity(NAMES.len());
    let mut random = DemoRandom(seed);
    let mut counts: [usize; NAMES.len()] = std::array::from_fn(|_| random.below(201));
    counts[0] = 0;
    counts[1] = 200;
    for i in (1..counts.len()).rev() {
        let j = random.below(i + 1);
        counts.swap(i, j);
    }
    for (i, name) in NAMES.into_iter().enumerate() {
        let col = (i % 5) as i32;
        let row = (i / 5) as i32;
        let anchor = (
            col * 24 + random.below(5) as i32,
            row * 24 - col * 12 + random.below(5) as i32,
        );
        let mut tasks = Vec::with_capacity(counts[i]);
        let mut frontier = vec![anchor];
        let mut seen = HashSet::from([anchor]);
        for number in 1..=counts[i] {
            let cell = frontier.swap_remove(random.below(frontier.len()));
            let kind = if counts[i] == 200 && number <= EXAMPLES.len() {
                EXAMPLES[number - 1]
            } else {
                match random.below(30) {
                    0..=2 => Status::Running,
                    3..=4 => Status::Waiting,
                    5 => Status::Blocked,
                    6 => Status::Failed,
                    7 => Status::Queued,
                    8 => Status::Stopped,
                    9..=15 => Status::Completed,
                    _ => Status::Idle,
                }
            };
            tasks.push(SceneTask {
                cell,
                title: format!("{name} task {number}"),
                objective: "Fictional task in the large map demo.".into(),
                status: kind,
                detail: status_detail(kind).map(str::to_owned),
                linked_from: Vec::new(),
            });
            for next in neighbors(cell) {
                // A radius of 8 contains 217 cells, enough for 200 tasks.
                let (q, r) = (next.0 - anchor.0, next.1 - anchor.1);
                if q.abs().max(r.abs()).max((q + r).abs()) <= 8 && seen.insert(next) {
                    frontier.push(next);
                }
            }
        }
        territories.push(SceneTerritory {
            name: name.into(),
            anchor,
            workspace: workspace.to_owned(),
            tasks,
        });
    }
    territories
}

fn status_detail(status: Status) -> Option<&'static str> {
    match status {
        Status::Blocked => Some("A required dependency is unavailable."),
        Status::Failed => Some("The last verification command failed."),
        Status::Waiting => Some("Which approach should this task use?"),
        _ => None,
    }
}

// A reproducible, dependency-free generator for fictional layout data.
struct DemoRandom(u64);

impl DemoRandom {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % limit as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use menda::ui::map::Map;

    #[test]
    fn large_scene_keeps_twenty_connected_territories_and_both_count_limits() {
        let territories = scene(Path::new("/fixture"), 42);
        assert_eq!(territories.len(), 20);
        assert!(
            territories
                .iter()
                .any(|territory| territory.tasks.is_empty())
        );
        assert!(
            territories
                .iter()
                .any(|territory| territory.tasks.len() == 200)
        );
        for territory in &territories {
            assert!(
                territory.tasks.len() <= 200,
                "{} task limit",
                territory.name
            );
            let cells: HashSet<_> = territory.tasks.iter().map(|task| task.cell).collect();
            let mut seen = HashSet::from([territory.anchor]);
            let mut frontier = vec![territory.anchor];
            while let Some(cell) = frontier.pop() {
                for next in neighbors(cell) {
                    if cells.contains(&next) && seen.insert(next) {
                        frontier.push(next);
                    }
                }
            }
            assert!(cells.is_subset(&seen), "{} stays connected", territory.name);
        }
        for status in [
            Status::Idle,
            Status::Running,
            Status::Waiting,
            Status::Blocked,
            Status::Failed,
            Status::Completed,
            Status::Queued,
            Status::Cancelling,
            Status::Stopped,
        ] {
            assert!(
                territories
                    .iter()
                    .flat_map(|territory| &territory.tasks)
                    .any(|task| task.status == status),
                "large scene contains {status:?}"
            );
        }
        Map::new(territories).expect("the large scene fits the production map");
    }
}
