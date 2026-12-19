use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Deserializer};

use super::{Session, Tokens, Usage};

mod prices;

pub(crate) fn home() -> Option<PathBuf> {
    let configured = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    configured.map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join(".claude"))
    })
}

// Claude Code replaces each UTF-16 code unit that is not ASCII alphanumeric with '-'.
pub(crate) fn folder_name(workspace: &Path) -> String {
    workspace
        .to_string_lossy()
        .chars()
        .flat_map(|character| {
            if character.is_ascii_alphanumeric() {
                std::iter::repeat_n(character, 1)
            } else {
                std::iter::repeat_n('-', character.len_utf16())
            }
        })
        .collect()
}

#[derive(Debug, Default)]
pub(crate) struct Tally {
    located: HashMap<String, PathBuf>,
    missing: usize,
    count: Count,
}

impl Tally {
    pub(crate) fn usage(&self) -> &Usage {
        &self.count.usage
    }

    pub(crate) fn missing_transcripts(&self) -> usize {
        self.missing
    }

    pub(crate) fn update(&mut self, home: Option<&Path>, sessions: &[Session]) -> Result<()> {
        let Some(home) = home else {
            self.missing = sessions.len();
            return Ok(());
        };
        let mut files = Vec::new();
        let mut missing = 0;
        for session in sessions {
            match self.locate(home, session)? {
                Some(main) => {
                    files.extend(subagents(&main, &session.id)?);
                    files.push(main);
                }
                None => missing += 1,
            }
        }
        self.missing = missing;
        for file in &files {
            if length(file)? < self.count.offset(file) {
                self.count = Count::default();
                break;
            }
        }
        files.iter().try_for_each(|file| {
            self.count
                .read(file)
                .map_err(|error| unreadable(error, file))
        })
    }

    fn locate(&mut self, home: &Path, session: &Session) -> Result<Option<PathBuf>> {
        let plain_name = !session.id.is_empty()
            && session
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !plain_name {
            return Ok(None);
        }
        let name = format!("{}.jsonl", session.id);
        let projects = home.join("projects");
        let main = projects.join(folder_name(&session.workspace)).join(&name);
        if main.is_file() {
            return Ok(Some(main));
        }
        if let Some(located) = self.located.get(&session.id)
            && located.is_file()
        {
            return Ok(Some(located.clone()));
        }
        let Some(folders) = folder_entries(&projects)? else {
            return Ok(None);
        };
        for folder in folders {
            let candidate = folder.join(&name);
            if candidate.is_file() {
                self.located.insert(session.id.clone(), candidate.clone());
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }
}

fn subagents(main: &Path, id: &str) -> Result<Vec<PathBuf>> {
    let entries = folder_entries(&main.with_file_name(id).join("subagents"))?;
    let mut files = Vec::new();
    for path in entries.into_iter().flatten() {
        if path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
            && path.is_file()
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn folder_entries(folder: &Path) -> Result<Option<Vec<PathBuf>>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error, folder)),
    };
    entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<_>>()
        .map(Some)
        .map_err(|error| unreadable(error, folder))
}

fn length(file: &Path) -> Result<u64> {
    match fs::metadata(file) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(unreadable(error, file)),
    }
}

fn unreadable(error: io::Error, path: &Path) -> anyhow::Error {
    anyhow::Error::new(error).context(format!("could not read {}", path.display()))
}

#[derive(Debug, Default)]
struct Count {
    offsets: HashMap<PathBuf, u64>,
    // A reply can show on several lines, and a forked subagent transcript can copy the
    // last reply of its parent, so the IDs cover every transcript of the task.
    replies: HashSet<String>,
    usage: Usage,
}

impl Count {
    fn offset(&self, file: &Path) -> u64 {
        self.offsets.get(file).copied().unwrap_or(0)
    }

    fn read(&mut self, file: &Path) -> io::Result<()> {
        let start = self.offset(file);
        let mut opened = match File::open(file) {
            Ok(opened) => opened,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        opened.seek(SeekFrom::Start(start))?;
        let mut reader = BufReader::new(opened);
        let mut end = start;
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 && line.ends_with(b"\n") {
            end += line.len() as u64;
            self.add(&line);
            line.clear();
        }
        self.offsets.insert(file.to_owned(), end);
        Ok(())
    }

    fn add(&mut self, line: &[u8]) {
        let Ok(Line { message }) = serde_json::from_slice::<Line>(line) else {
            return;
        };
        if message.model == "<synthetic>" || !self.replies.insert(message.id) {
            return;
        }
        let usage = message.usage;
        self.usage.tokens += Tokens {
            input: usage.input_tokens,
            cache_write: usage.cache_creation_input_tokens,
            cache_read: usage.cache_read_input_tokens,
            output: usage.output_tokens,
        };
        match prices::cost(&message.model, &usage) {
            Ok(cost) => {
                self.usage.cost += cost;
                self.usage.priced_replies += 1;
            }
            Err(unpriced) => {
                self.usage.unpriced.insert(unpriced);
            }
        }
    }
}

#[derive(Deserialize)]
struct Line {
    message: Reply,
}

#[derive(Deserialize)]
struct Reply {
    id: String,
    model: String,
    usage: ReplyUsage,
}

#[derive(Deserialize)]
struct ReplyUsage {
    #[serde(default, deserialize_with = "null_as_zero")]
    input_tokens: u64,
    #[serde(default, deserialize_with = "null_as_zero")]
    cache_creation_input_tokens: u64,
    #[serde(default, deserialize_with = "null_as_zero")]
    cache_read_input_tokens: u64,
    #[serde(default, deserialize_with = "null_as_zero")]
    output_tokens: u64,
    cache_creation: Option<CacheCreation>,
    speed: Option<String>,
    inference_geo: Option<String>,
    server_tool_use: Option<ServerToolUse>,
}

#[derive(Deserialize)]
struct CacheCreation {
    #[serde(default, deserialize_with = "null_as_zero")]
    ephemeral_5m_input_tokens: u64,
    #[serde(default, deserialize_with = "null_as_zero")]
    ephemeral_1h_input_tokens: u64,
}

#[derive(Deserialize)]
struct ServerToolUse {
    #[serde(default, deserialize_with = "null_as_zero")]
    web_search_requests: u64,
}

fn null_as_zero<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    Ok(Option::<u64>::deserialize(deserializer)?.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use serde_json::{Value, json};

    use super::*;

    const WORKSPACE: &str = "/work/menda";
    const SESSION: &str = "0b9f6d3e-session";
    const OPUS: &str = "claude-opus-5-5";

    fn session(id: &str) -> Session {
        Session {
            id: id.into(),
            workspace: WORKSPACE.into(),
        }
    }

    fn tokens(input: u64, write_1h: u64, read: u64, output: u64) -> Value {
        json!({
            "input_tokens": input,
            "cache_creation_input_tokens": write_1h,
            "cache_read_input_tokens": read,
            "output_tokens": output,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 0,
                "ephemeral_1h_input_tokens": write_1h,
            },
            "server_tool_use": { "web_search_requests": 0, "web_fetch_requests": 0 },
            "service_tier": "standard",
            "inference_geo": "global",
            "speed": "standard",
        })
    }

    fn reply(id: &str, model: &str, usage: Value) -> String {
        let line = json!({
            "type": "assistant",
            "requestId": format!("req-{id}"),
            "sessionId": SESSION,
            "message": {
                "id": id,
                "model": model,
                "role": "assistant",
                "content": [{ "type": "text", "text": "Done." }],
                "usage": usage,
            },
        });
        format!("{line}\n")
    }

    fn opus(id: &str, output: u64) -> String {
        reply(id, OPUS, tokens(0, 0, 0, output))
    }

    struct Home {
        directory: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Self {
            Self {
                directory: tempfile::tempdir().expect("private Claude home"),
            }
        }

        fn path(&self) -> &Path {
            self.directory.path()
        }

        fn main(&self) -> PathBuf {
            self.project(&folder_name(Path::new(WORKSPACE)))
                .join(format!("{SESSION}.jsonl"))
        }

        fn project(&self, folder: &str) -> PathBuf {
            self.path().join("projects").join(folder)
        }

        fn subagent(&self, name: &str) -> PathBuf {
            self.project(&folder_name(Path::new(WORKSPACE)))
                .join(SESSION)
                .join("subagents")
                .join(name)
        }

        fn write(&self, file: &Path, text: &str) {
            fs::create_dir_all(file.parent().expect("transcript folder"))
                .expect("transcript folder");
            fs::write(file, text).expect("write transcript");
        }

        fn append(&self, file: &Path, text: &str) {
            let mut opened = fs::OpenOptions::new()
                .append(true)
                .open(file)
                .expect("open transcript");
            opened
                .write_all(text.as_bytes())
                .expect("append transcript");
        }

        fn update(&self, tally: &mut Tally) {
            tally
                .update(Some(self.path()), &[session(SESSION)])
                .expect("read transcripts");
        }

        fn tally(&self) -> Tally {
            let mut tally = Tally::default();
            self.update(&mut tally);
            tally
        }
    }

    fn assert_cost(found: f64, expected: f64) {
        assert!(
            (found - expected).abs() < 1e-9,
            "cost {found} against {expected}"
        );
    }

    #[test]
    fn folder_names_replace_every_utf16_unit_that_is_not_ascii_alphanumeric() {
        for (workspace, folder) in [
            ("/Users/jack/code/menda", "-Users-jack-code-menda"),
            ("/tmp/my.repo_v2", "-tmp-my-repo-v2"),
            ("/home/rené/work", "-home-ren--work"),
            ("/home/🦀/work", "-home----work"),
        ] {
            assert_eq!(folder_name(Path::new(workspace)), folder, "{workspace}");
        }
    }

    #[test]
    fn a_transcript_in_another_project_folder_is_found() {
        let home = Home::new();
        let elsewhere = home
            .project("-moved-checkout")
            .join(format!("{SESSION}.jsonl"));
        home.write(&elsewhere, &opus("a", 10));
        home.write(
            &home.project("-moved-checkout").join("other.jsonl"),
            &opus("b", 100),
        );
        let mut tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 10);
        assert_eq!(tally.missing_transcripts(), 0);

        home.append(&elsewhere, &opus("c", 5));
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 15);
    }

    #[test]
    fn the_tally_sums_every_session_and_counts_the_sessions_without_a_transcript() {
        let home = Home::new();
        home.write(&home.main(), &opus("a", 1));
        let other = Session {
            id: "second".into(),
            workspace: "/work/other".into(),
        };
        home.write(
            &home
                .project(&folder_name(&other.workspace))
                .join("second.jsonl"),
            &opus("b", 10),
        );
        let mut tally = Tally::default();
        tally
            .update(
                Some(home.path()),
                &[session(SESSION), other, session("never-prompted")],
            )
            .expect("read transcripts");
        assert_eq!(tally.usage().tokens.output, 11);
        assert_eq!(tally.usage().priced_replies, 2);
        assert_eq!(tally.missing_transcripts(), 1);
    }

    #[test]
    fn a_later_read_starts_at_the_saved_offset() {
        let home = Home::new();
        let (first, rewritten) = (opus("a", 7), opus("b", 8));
        assert_eq!(first.len(), rewritten.len());
        home.write(&home.main(), &first);
        let mut tally = home.tally();
        home.write(&home.main(), &rewritten);
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 7);
        assert_eq!(tally.usage().priced_replies, 1);
    }

    struct Locked(PathBuf);

    impl Locked {
        fn new(path: PathBuf) -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;
            if rustix::process::geteuid().is_root() {
                return None;
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("lock folder");
            Some(Self(path))
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }

    #[test]
    fn an_unreadable_projects_folder_is_an_error_that_names_the_folder() {
        let home = Home::new();
        let projects = home.path().join("projects");
        fs::create_dir_all(&projects).expect("projects folder");
        let Some(_locked) = Locked::new(projects.clone()) else {
            return;
        };
        let error = Tally::default()
            .update(Some(home.path()), &[session(SESSION)])
            .expect_err("the projects folder cannot be read");
        assert!(
            format!("{error:#}").starts_with(&format!("could not read {}: ", projects.display())),
            "{error:#}"
        );
        assert_eq!(
            error
                .root_cause()
                .downcast_ref::<io::Error>()
                .map(io::Error::kind),
            Some(io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn a_session_without_a_transcript_counts_as_missing() {
        let home = Home::new();
        let mut tally = home.tally();
        assert_eq!(tally.missing_transcripts(), 1);
        assert_eq!(*tally.usage(), Usage::default());

        tally
            .update(None, &[session(SESSION), session("other")])
            .expect("no Claude home");
        assert_eq!(tally.missing_transcripts(), 2);

        home.write(&home.main(), &opus("a", 1));
        home.update(&mut tally);
        assert_eq!(tally.missing_transcripts(), 0);
        assert_eq!(tally.usage().tokens.output, 1);

        home.write(&home.project("escape.jsonl"), &opus("b", 10));
        tally
            .update(Some(home.path()), &[session("../escape")])
            .expect("read transcripts");
        assert_eq!(tally.missing_transcripts(), 1);
        assert_eq!(tally.usage().tokens.output, 1);
    }

    #[test]
    fn a_reply_on_several_lines_counts_once() {
        let home = Home::new();
        let line = opus("a", 7);
        home.write(&home.main(), &format!("{line}{line}{line}"));
        let tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 7);
        assert_eq!(tally.usage().priced_replies, 1);
    }

    #[test]
    fn subagent_transcripts_count_and_a_forked_copy_of_the_last_reply_counts_once() {
        let home = Home::new();
        home.write(&home.main(), &format!("{}{}", opus("a", 1), opus("b", 10)));
        home.write(
            &home.subagent("agent-1.jsonl"),
            &format!("{}{}", opus("b", 10), opus("c", 100)),
        );
        home.write(&home.subagent("agent-2.jsonl"), &opus("d", 1_000));
        home.write(&home.subagent("agent-1.meta.json"), &opus("e", 10_000));
        home.write(
            &home.subagent("model-calls/calls.jsonl.record"),
            &opus("f", 100_000),
        );
        home.write(
            &home.subagent("model-calls/nested.jsonl"),
            &opus("g", 1_000_000),
        );
        let tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 1_111);
        assert_eq!(tally.usage().priced_replies, 4);
    }

    #[test]
    fn synthetic_and_malformed_lines_add_nothing() {
        let home = Home::new();
        let synthetic = reply("s", "<synthetic>", tokens(0, 0, 0, 0));
        home.write(
            &home.main(),
            &format!(
                "{synthetic}not json\n{}\n{{\"message\":{{\"id\":\"x\"}}}}\n{}",
                json!({ "type": "user", "message": { "role": "user", "content": "Hi" } }),
                opus("a", 3)
            ),
        );
        let tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 3);
        assert_eq!(tally.usage().priced_replies, 1);
        assert!(tally.usage().unpriced.is_empty());
    }

    #[test]
    fn unknown_models_and_speeds_count_tokens_without_a_price() {
        let home = Home::new();
        let mut fast_sonnet = tokens(0, 0, 0, 20);
        fast_sonnet["speed"] = json!("fast");
        let mut turbo = tokens(0, 0, 0, 40);
        turbo["speed"] = json!("turbo");
        let mut moon = tokens(0, 0, 0, 80);
        moon["inference_geo"] = json!("moon");
        home.write(
            &home.main(),
            &[
                opus("a", 1_000_000),
                reply("b", "claude-future-9", tokens(0, 0, 0, 10)),
                reply("c", "claude-sonnet-5-5", fast_sonnet),
                reply("d", OPUS, turbo),
                reply("e", "claude-haiku-4-5", moon),
            ]
            .concat(),
        );
        let usage = home.tally().usage().clone();
        assert_eq!(usage.tokens.output, 1_000_150);
        assert_eq!(usage.priced_replies, 1);
        assert_cost(usage.cost, 20.0);
        assert_eq!(
            usage.unpriced.into_iter().collect::<Vec<_>>(),
            [
                "claude-future-9",
                "claude-haiku-4-5 in moon",
                "claude-opus-5-5 at speed turbo",
                "claude-sonnet-5-5 at speed fast",
            ]
        );
    }

    #[test]
    fn null_token_counts_count_as_zero() {
        let home = Home::new();
        let usage = json!({
            "input_tokens": 1_000_000,
            "cache_creation_input_tokens": null,
            "cache_read_input_tokens": null,
            "output_tokens": 1_000_000,
            "cache_creation": null,
            "server_tool_use": { "web_search_requests": null },
            "speed": null,
            "inference_geo": null,
        });
        home.write(&home.main(), &reply("a", OPUS, usage));
        let usage = home.tally().usage().clone();
        assert_eq!(
            usage.tokens,
            Tokens {
                input: 1_000_000,
                cache_write: 0,
                cache_read: 0,
                output: 1_000_000,
            }
        );
        assert_cost(usage.cost, 24.0);
    }

    #[test]
    fn a_partial_last_line_counts_once_after_it_ends() {
        let home = Home::new();
        let line = opus("b", 20);
        let (head, tail) = line.split_at(line.len() / 2);
        home.write(&home.main(), &format!("{}{head}", opus("a", 1)));
        let mut tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 1);

        home.append(&home.main(), tail);
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 21);
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 21);
        assert_eq!(tally.usage().priced_replies, 2);
    }

    #[test]
    fn appended_replies_add_only_their_usage() {
        let home = Home::new();
        home.write(&home.main(), &opus("a", 1));
        let mut tally = home.tally();
        home.append(&home.main(), &format!("{}{}", opus("b", 10), opus("a", 1)));
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 11);
        home.write(&home.subagent("agent-1.jsonl"), &opus("c", 100));
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 111);
        assert_cost(tally.usage().cost, 111.0 * 20.0 / 1e6);
    }

    #[test]
    fn a_shorter_transcript_restarts_the_count() {
        let home = Home::new();
        home.write(&home.main(), &format!("{}{}", opus("a", 1), opus("b", 10)));
        home.write(&home.subagent("agent-1.jsonl"), &opus("c", 100));
        let mut tally = home.tally();
        assert_eq!(tally.usage().tokens.output, 111);

        home.write(&home.main(), &opus("d", 5));
        home.update(&mut tally);
        assert_eq!(tally.usage().tokens.output, 105);
        assert_eq!(tally.usage().priced_replies, 2);
    }
}
