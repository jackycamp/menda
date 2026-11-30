//! Default names for tasks without a user-supplied title.

use uuid::Uuid;

/// Return an adjective and animal name for the supplied random seed.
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
