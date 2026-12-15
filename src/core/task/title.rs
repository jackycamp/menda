//! Title rules.

use uuid::Uuid;

const MAX_BYTES: usize = 512;

// Returns the title without surrounding white space.
pub(crate) fn checked(title: &str) -> Result<&str, String> {
    if title.len() > MAX_BYTES {
        return Err(format!("A task title must be at most {MAX_BYTES} bytes."));
    }
    if title.chars().any(char::is_control) {
        return Err("A task title must be one line without control characters.".into());
    }
    let title = title.trim();
    if title.is_empty() {
        return Err("A task title is required.".into());
    }
    Ok(title)
}

pub(crate) fn generate(seed: Uuid) -> String {
    const ADJECTIVES: [&str; 32] = [
        "alert", "bold", "brave", "bright", "brisk", "calm", "cheery", "clever", "cozy", "curious",
        "eager", "fair", "fast", "gentle", "glad", "grand", "happy", "jolly", "keen", "kind",
        "lively", "lucky", "merry", "mighty", "nimble", "plucky", "quiet", "ready", "sharp",
        "smart", "swift", "tidy",
    ];
    const ANIMALS: [&str; 32] = [
        "badger", "bat", "bear", "bee", "bison", "boar", "camel", "crane", "dingo", "duck",
        "eagle", "falcon", "ferret", "fox", "gecko", "goat", "hare", "heron", "hippo", "koala",
        "lemur", "lynx", "moose", "otter", "owl", "panda", "puffin", "rabbit", "raven", "seal",
        "tiger", "yak",
    ];
    let [adjective, animal, ..] = *seed.as_bytes();
    format!(
        "{}-{}",
        ADJECTIVES[usize::from(adjective) % ADJECTIVES.len()],
        ANIMALS[usize::from(animal) % ANIMALS.len()]
    )
}
