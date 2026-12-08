use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params};

use super::{Anchor, Carry, Counts, Spent, Tokens};
use crate::model::AgentKind;

const BUSY_TIMEOUT_MS: u64 = 250;
const BATCH_ROWS: i64 = 256;
const STEP_TIME_BYTES: usize = 32;
const MS_PER_SECOND: u64 = 1_000;
const OPENCODE_ROWS: &str = "SELECT id, time_created, \
    CAST(COALESCE(json_extract(data, '$.time.completed'), time_created) AS INTEGER), \
    json_extract(data, '$.time.completed') IS NOT NULL, \
    COALESCE(json_extract(data, '$.modelID'), ''), \
    CAST(COALESCE(json_extract(data, '$.tokens.input'), 0) AS INTEGER), \
    CAST(COALESCE(json_extract(data, '$.tokens.output'), 0) AS INTEGER), \
    CAST(COALESCE(json_extract(data, '$.tokens.reasoning'), 0) AS INTEGER), \
    CAST(COALESCE(json_extract(data, '$.tokens.cache.read'), 0) AS INTEGER), \
    CAST(COALESCE(json_extract(data, '$.tokens.cache.write'), 0) AS INTEGER) \
    FROM message \
    WHERE session_id = ?1 AND time_created >= ?2 AND json_extract(data, '$.role') = 'assistant' \
    ORDER BY time_created, id LIMIT ?3";
const ANTIGRAVITY_ROWS: &str = "SELECT idx, data FROM gen_metadata WHERE idx >= ?1 ORDER BY idx LIMIT ?2";
const ANTIGRAVITY_STEP: &str = "SELECT substr(metadata, 1, ?2) FROM steps WHERE idx = ?1";
const GENERATION_STEPS: u64 = 2;
const GENERATION_META: u64 = 1;
const META_USAGE: u64 = 4;
const META_MODEL: u64 = 19;
const USAGE_INPUT: u64 = 2;
const USAGE_OUTPUT: u64 = 3;
const USAGE_CACHE_WRITE: u64 = 4;
const USAGE_CACHE_READ: u64 = 5;
const USAGE_MESSAGE: u64 = 7;
const STEP_TIME: u64 = 1;
const TIME_SECONDS: u64 = 1;

enum Wire<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

fn wire_fields(bytes: &[u8]) -> Vec<(u64, Wire<'_>)> {
    let mut at = 0;
    let mut found = Vec::new();
    while at < bytes.len() {
        let Some(key) = varint(bytes, &mut at) else { break };
        let field = key >> 3;
        match key & 7 {
            0 => {
                let Some(value) = varint(bytes, &mut at) else { break };
                found.push((field, Wire::Varint(value)));
            }
            1 | 5 => {
                let width = if key & 7 == 1 { 8 } else { 4 };
                if at + width > bytes.len() {
                    break;
                }
                at += width;
            }
            2 => {
                let Some(len) = varint(bytes, &mut at).and_then(|len| usize::try_from(len).ok()) else { break };
                let Some(end) = at.checked_add(len).filter(|end| *end <= bytes.len()) else { break };
                found.push((field, Wire::Bytes(&bytes[at..end])));
                at = end;
            }
            _ => break,
        }
    }
    found
}

fn varint_of(fields: &[(u64, Wire)], key: u64) -> u64 {
    fields
        .iter()
        .find_map(|(field, wire)| match wire {
            Wire::Varint(value) if *field == key => Some(*value),
            _ => None,
        })
        .unwrap_or(0)
}

fn bytes_of<'a>(fields: &[(u64, Wire<'a>)], key: u64) -> Option<&'a [u8]> {
    fields.iter().find_map(|(field, wire)| match wire {
        Wire::Bytes(bytes) if *field == key => Some(*bytes),
        _ => None,
    })
}

struct Generation {
    id: String,
    model: String,
    counts: Counts,
    at: u64,
}

struct Batch {
    rows: Vec<Generation>,
    next: u64,
}

fn open(path: &Path) -> Option<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags).ok()?;
    connection.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS)).ok()?;
    Some(connection)
}

fn opencode_batch(connection: &Connection, session: &str, from: u64) -> Option<Batch> {
    let mut statement = connection.prepare_cached(OPENCODE_ROWS).ok()?;
    let from_time = i64::try_from(from).unwrap_or(i64::MAX);
    let found = statement
        .query_map(params![session, from_time, BATCH_ROWS], |row| {
            let number = |index: usize| row.get::<_, i64>(index).map(|value| u64::try_from(value).unwrap_or(0));
            let created = number(1)?;
            let completed: bool = row.get(3)?;
            let output = number(6)?.saturating_add(number(7)?);
            let generation = Generation {
                id: row.get(0)?,
                at: number(2)?,
                model: row.get(4)?,
                counts: Counts { input: number(5)?, output, cache_read: number(8)?, cache_write: number(9)? },
            };
            Ok((created, completed, generation))
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let next = found.iter().rev().find(|(_, completed, _)| *completed).map_or(from, |(created, _, _)| *created);
    let rows = found.into_iter().map(|(_, _, generation)| generation).filter(|g| !g.counts.is_zero()).collect();
    Some(Batch { rows, next })
}

fn antigravity_step_time(connection: &Connection, step: u64) -> Option<u64> {
    let mut statement = connection.prepare_cached(ANTIGRAVITY_STEP).ok()?;
    let head: Vec<u8> =
        statement.query_row(params![i64::try_from(step).ok()?, STEP_TIME_BYTES as i64], |row| row.get(0)).ok()?;
    let stamp = wire_fields(bytes_of(&wire_fields(&head), STEP_TIME)?);
    Some(varint_of(&stamp, TIME_SECONDS).saturating_mul(MS_PER_SECOND)).filter(|at| *at > 0)
}

fn antigravity_generation(connection: &Connection, idx: u64, data: &[u8], now: u64) -> Option<Generation> {
    let top = wire_fields(data);
    let meta = wire_fields(bytes_of(&top, GENERATION_META)?);
    let usage = wire_fields(bytes_of(&meta, META_USAGE)?);
    let counts = Counts {
        input: varint_of(&usage, USAGE_INPUT),
        output: varint_of(&usage, USAGE_OUTPUT),
        cache_read: varint_of(&usage, USAGE_CACHE_READ),
        cache_write: varint_of(&usage, USAGE_CACHE_WRITE),
    };
    if counts.is_zero() {
        return None;
    }
    let steps = bytes_of(&top, GENERATION_STEPS).unwrap_or(&[]);
    let at = varint(steps, &mut 0).and_then(|step| antigravity_step_time(connection, step)).unwrap_or(now);
    let id = bytes_of(&usage, USAGE_MESSAGE)
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| idx.to_string());
    let model = bytes_of(&meta, META_MODEL).map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    Some(Generation { id, model: model.unwrap_or_default(), counts, at })
}

fn antigravity_batch(connection: &Connection, from: u64, now: u64) -> Option<Batch> {
    let mut statement = connection.prepare_cached(ANTIGRAVITY_ROWS).ok()?;
    let from_row = i64::try_from(from).unwrap_or(i64::MAX);
    let found = statement
        .query_map(params![from_row, BATCH_ROWS], |row| {
            Ok((u64::try_from(row.get::<_, i64>(0)?).unwrap_or(0), row.get::<_, Option<Vec<u8>>>(1)?))
        })
        .ok()?
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let mut next = from;
    let mut rows = Vec::new();
    for (idx, data) in &found {
        let Some(generation) = data.as_deref().and_then(|data| antigravity_generation(connection, *idx, data, now))
        else {
            continue;
        };
        rows.push(generation);
        next = idx + 1;
    }
    Some(Batch { rows, next })
}

impl Tokens {
    pub(super) fn advance_database(
        &mut self,
        kind: AgentKind,
        path: &Path,
        session: &str,
        now: u64,
        out: &mut Vec<Spent>,
    ) -> bool {
        let Some(connection) = open(path) else { return false };
        let name = path.to_string_lossy().into_owned();
        let before = (self.offset, self.file.clone());
        let recorded = out.len();
        if self.file.as_deref() != Some(name.as_str()) || self.carry.session != session {
            self.file = Some(name);
            self.offset = 0;
            self.carry = Carry { session: session.to_string(), ..Carry::default() };
        }
        let batch = match kind {
            AgentKind::Antigravity => antigravity_batch(&connection, self.offset, now),
            _ => opencode_batch(&connection, session, self.offset),
        };
        let Some(batch) = batch else { return false };
        self.anchor = Anchor { len: 1, hash: 0 };
        let scope = format!("{session}:");
        for generation in batch.rows {
            self.message_usage(&scope, &generation.id, &generation.model, generation.counts, generation.at, out);
        }
        self.offset = batch.next;
        self.drop_old_buckets(now);
        before != (self.offset, self.file.clone()) || out.len() != recorded
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::super::{antigravity_database, sessions_database};
    use super::*;
    use crate::util::now_ms;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orkai-tokens-db-{name}-{}-{}", std::process::id(), now_ms()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn opencode_db(dir: &Path) -> (PathBuf, Connection) {
        let path = dir.join("opencode.db");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE message (id text PRIMARY KEY, session_id text NOT NULL, time_created integer NOT NULL, \
                 time_updated integer NOT NULL, data text NOT NULL);
                 CREATE INDEX message_session_time_created_id_idx ON message (session_id, time_created, id);",
            )
            .unwrap();
        (path, connection)
    }

    fn assistant(
        connection: &Connection,
        id: &str,
        session: &str,
        created: u64,
        model: &str,
        tokens: [u64; 5],
        completed: bool,
    ) {
        let time = if completed {
            format!("{{\"created\":{created},\"completed\":{}}}", created + 10)
        } else {
            format!("{{\"created\":{created}}}")
        };
        let data = format!(
            "{{\"role\":\"assistant\",\"modelID\":\"{model}\",\"providerID\":\"p\",\"time\":{time},\"tokens\":\
             {{\"input\":{},\"output\":{},\"reasoning\":{},\"cache\":{{\"read\":{},\"write\":{}}}}}}}",
            tokens[0], tokens[1], tokens[2], tokens[3], tokens[4]
        );
        connection
            .execute(
                "INSERT OR REPLACE INTO message VALUES (?1, ?2, ?3, ?3, ?4)",
                params![id, session, i64::try_from(created).unwrap(), data],
            )
            .unwrap();
    }

    fn model_total(tokens: &Tokens, model: &str) -> Counts {
        tokens.models.get(model).copied().unwrap_or_default()
    }

    fn day() -> u64 {
        now_ms()
    }

    #[test]
    fn opencode_messages_are_summed_per_model_of_the_session_and_nothing_else() {
        let dir = scratch("opencode-sum");
        let (path, connection) = opencode_db(&dir);
        assistant(&connection, "msg_1", "ses_a", 1_000, "alpha", [100, 20, 5, 300, 7], true);
        assistant(&connection, "msg_2", "ses_a", 2_000, "beta", [10, 2, 0, 0, 0], true);
        assistant(&connection, "msg_3", "ses_a", 3_000, "alpha", [1, 1, 1, 1, 1], true);
        assistant(&connection, "msg_4", "ses_b", 2_500, "alpha", [999, 999, 999, 999, 999], true);
        connection
            .execute(
                "INSERT INTO message VALUES ('msg_5', 'ses_a', 2_600, 2_600, '{\"role\":\"user\",\"modelID\":\"alpha\"}')",
                [],
            )
            .unwrap();
        let mut tokens = Tokens::default();
        let mut spent = Vec::new();
        assert!(tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut spent));
        assert_eq!(model_total(&tokens, "alpha"), Counts { input: 101, output: 27, cache_read: 301, cache_write: 8 });
        assert_eq!(model_total(&tokens, "beta"), Counts { input: 10, output: 2, cache_read: 0, cache_write: 0 });
        assert_eq!(spent.len(), 3);
        assert_eq!(tokens.total.input, 111);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opencode_next_tick_reads_only_the_new_messages_and_a_restart_does_not_count_again() {
        let dir = scratch("opencode-incremental");
        let (path, connection) = opencode_db(&dir);
        assistant(&connection, "msg_1", "ses_a", 1_000, "alpha", [100, 20, 0, 0, 0], true);
        assistant(&connection, "msg_2", "ses_a", 2_000, "alpha", [50, 10, 0, 0, 0], true);
        let mut tokens = Tokens::default();
        let mut first = Vec::new();
        assert!(tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut first));
        let mut idle = Vec::new();
        assert!(!tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut idle));
        assert!(idle.is_empty());
        assistant(&connection, "msg_3", "ses_a", 3_000, "alpha", [7, 3, 0, 0, 0], true);
        let mut next = Vec::new();
        assert!(tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut next));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].counts, Counts { input: 7, output: 3, cache_read: 0, cache_write: 0 });
        assert_eq!(tokens.total.input, 157);

        let saved = serde_json::to_string(&tokens).unwrap();
        let state = tokens.state();
        let mut restarted: Tokens = serde_json::from_str(&saved).unwrap();
        restarted.restore(state);
        let mut again = Vec::new();
        assert!(!restarted.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut again));
        assert!(again.is_empty());
        assert_eq!(restarted.total, tokens.total);

        let mut lost = Tokens::default();
        let mut replay = Vec::new();
        assert!(lost.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut replay));
        let mut keys: Vec<&String> = first.iter().chain(next.iter()).map(|spent| &spent.key).collect();
        let mut replayed: Vec<&String> = replay.iter().map(|spent| &spent.key).collect();
        keys.sort();
        replayed.sort();
        assert_eq!(keys, replayed);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opencode_message_still_running_is_counted_once_and_grows_into_its_final_numbers() {
        let dir = scratch("opencode-running");
        let (path, connection) = opencode_db(&dir);
        assistant(&connection, "msg_1", "ses_a", 1_000, "alpha", [10, 1, 0, 0, 0], true);
        assistant(&connection, "msg_2", "ses_a", 2_000, "alpha", [0, 0, 0, 0, 0], false);
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out);
        assert_eq!(tokens.total.input, 10);
        assert_eq!(tokens.offset, 1_000);
        assistant(&connection, "msg_2", "ses_a", 2_000, "alpha", [30, 4, 0, 0, 0], true);
        tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out);
        assert_eq!(tokens.total, Counts { input: 40, output: 5, cache_read: 0, cache_write: 0 });
        assert_eq!(tokens.offset, 2_000);
        tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out);
        assert_eq!(tokens.total.input, 40);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_session_change_in_the_same_database_starts_from_the_beginning_of_the_new_session() {
        let dir = scratch("opencode-session");
        let (path, connection) = opencode_db(&dir);
        assistant(&connection, "msg_1", "ses_a", 5_000, "alpha", [10, 1, 0, 0, 0], true);
        assistant(&connection, "msg_2", "ses_b", 1_000, "alpha", [20, 2, 0, 0, 0], true);
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out);
        tokens.advance_session(AgentKind::Opencode, &path, "ses_b", day(), &mut out);
        assert_eq!(tokens.total.input, 30);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_or_locked_database_skips_the_tick_without_touching_the_state() {
        let dir = scratch("opencode-locked");
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        assert!(!tokens.advance_session(AgentKind::Opencode, &dir.join("none.db"), "ses_a", day(), &mut out));
        assert!(!tokens.advance_session(AgentKind::Antigravity, &dir.join("none.db"), "ses_a", day(), &mut out));
        assert_eq!(tokens, Tokens::default());

        let (path, connection) = opencode_db(&dir);
        assistant(&connection, "msg_1", "ses_a", 1_000, "alpha", [10, 1, 0, 0, 0], true);
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert!(!tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out));
        assert!(out.is_empty() && tokens.is_empty());
        connection.execute_batch("COMMIT").unwrap();
        assert!(tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out));
        assert_eq!(tokens.total.input, 10);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_database_without_the_expected_tables_is_skipped() {
        let dir = scratch("opencode-schema");
        let path = dir.join("opencode.db");
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE other (id integer)").unwrap();
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        assert!(!tokens.advance_session(AgentKind::Opencode, &path, "ses_a", day(), &mut out));
        assert!(!tokens.advance_session(AgentKind::Antigravity, &path, "ses_a", day(), &mut out));
        assert!(out.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    fn put_varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn put_number(out: &mut Vec<u8>, field: u64, value: u64) {
        put_varint(out, field << 3);
        put_varint(out, value);
    }

    fn put_bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
        put_varint(out, field << 3 | 2);
        put_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn generation_blob(model: Option<&str>, message: &str, tokens: [u64; 4], step: u64) -> Vec<u8> {
        let mut usage = Vec::new();
        put_number(&mut usage, 1, 1528);
        put_number(&mut usage, 2, tokens[0]);
        put_number(&mut usage, 3, tokens[1]);
        if tokens[2] > 0 {
            put_number(&mut usage, 4, tokens[2]);
        }
        if tokens[3] > 0 {
            put_number(&mut usage, 5, tokens[3]);
        }
        put_number(&mut usage, 6, 24);
        put_bytes(&mut usage, 7, message.as_bytes());
        let mut meta = Vec::new();
        put_number(&mut meta, 3, 1528);
        put_bytes(&mut meta, 4, &usage);
        if let Some(model) = model {
            put_bytes(&mut meta, 19, model.as_bytes());
        }
        let mut blob = Vec::new();
        put_bytes(&mut blob, 1, &meta);
        put_bytes(&mut blob, 2, &[step as u8, step as u8 + 1]);
        blob
    }

    fn step_blob(seconds: u64) -> Vec<u8> {
        let mut stamp = Vec::new();
        put_number(&mut stamp, 1, seconds);
        put_number(&mut stamp, 2, 554_793_900);
        let mut blob = Vec::new();
        put_bytes(&mut blob, 1, &stamp);
        put_number(&mut blob, 3, 2);
        blob
    }

    fn antigravity_db(dir: &Path, session: &str) -> (PathBuf, Connection) {
        let folder = dir.join("conversations");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{session}.db"));
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE steps (idx integer, metadata blob, PRIMARY KEY (idx));
                 CREATE TABLE gen_metadata (idx integer, data blob, size integer NOT NULL DEFAULT 0, PRIMARY KEY (idx));",
            )
            .unwrap();
        (path, connection)
    }

    fn put_generation(connection: &Connection, idx: i64, data: &[u8]) {
        connection
            .execute("INSERT OR REPLACE INTO gen_metadata (idx, data) VALUES (?1, ?2)", params![idx, data])
            .unwrap();
    }

    #[test]
    fn antigravity_generations_are_summed_with_their_model_time_and_cache_and_read_only_once() {
        let dir = scratch("agy");
        let session = "17e6c292-7e35-407d-96e6-b8a3c7e89454";
        let (path, connection) = antigravity_db(&dir, session);
        connection
            .execute("INSERT INTO steps (idx, metadata) VALUES (3, ?1)", params![step_blob(1_795_703_281)])
            .unwrap();
        put_generation(&connection, 0, &generation_blob(None, "bot-0", [0, 0, 0, 0], 3));
        put_generation(&connection, 1, &generation_blob(Some("gemini-x"), "bot-1", [100, 20, 0, 400], 3));
        put_generation(&connection, 2, &generation_blob(Some("gemini-x"), "bot-2", [50, 10, 8, 0], 9));
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        assert!(tokens.advance_session(AgentKind::Antigravity, &path, session, 42, &mut out));
        assert_eq!(
            model_total(&tokens, "gemini-x"),
            Counts { input: 150, output: 30, cache_read: 400, cache_write: 8 }
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].at, 1_795_703_281_000);
        assert_eq!(out[1].at, 42);
        assert!(out[0].key.contains("bot-1"));
        assert!(tokens.has_state());

        let mut idle = Vec::new();
        assert!(!tokens.advance_session(AgentKind::Antigravity, &path, session, 42, &mut idle));
        assert!(idle.is_empty());
        put_generation(&connection, 3, &generation_blob(Some("gemini-x"), "bot-3", [5, 1, 0, 0], 9));
        assert!(tokens.advance_session(AgentKind::Antigravity, &path, session, 42, &mut idle));
        assert_eq!(idle.len(), 1);
        assert_eq!(tokens.total.input, 155);

        let mut lost = Tokens::default();
        let mut replay = Vec::new();
        lost.advance_session(AgentKind::Antigravity, &path, session, 42, &mut replay);
        let keys: Vec<&String> = out.iter().chain(idle.iter()).map(|spent| &spent.key).collect();
        let replayed: Vec<&String> = replay.iter().map(|spent| &spent.key).collect();
        assert_eq!(keys, replayed);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn antigravity_row_without_usage_at_the_end_is_read_again_when_it_gets_its_numbers() {
        let dir = scratch("agy-late");
        let session = "17e6c292-7e35-407d-96e6-b8a3c7e89454";
        let (path, connection) = antigravity_db(&dir, session);
        put_generation(&connection, 0, &generation_blob(Some("m"), "bot-0", [10, 1, 0, 0], 1));
        put_generation(&connection, 1, &[]);
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        tokens.advance_session(AgentKind::Antigravity, &path, session, 7, &mut out);
        assert_eq!((tokens.total.input, tokens.offset), (10, 1));
        put_generation(&connection, 1, &generation_blob(Some("m"), "bot-1", [20, 2, 0, 0], 1));
        tokens.advance_session(AgentKind::Antigravity, &path, session, 7, &mut out);
        assert_eq!((tokens.total.input, tokens.offset), (30, 2));
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_blob_is_ignored_and_never_panics() {
        let dir = scratch("agy-damaged");
        let session = "17e6c292-7e35-407d-96e6-b8a3c7e89454";
        let (path, connection) = antigravity_db(&dir, session);
        put_generation(&connection, 0, &[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
        put_generation(&connection, 1, &[0x0a, 0x05, 0x01]);
        put_generation(&connection, 2, &generation_blob(Some("m"), "bot-2", [3, 1, 0, 0], 1));
        let mut tokens = Tokens::default();
        let mut out = Vec::new();
        tokens.advance_session(AgentKind::Antigravity, &path, session, 7, &mut out);
        assert_eq!(tokens.total.input, 3);
        drop(connection);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_databases_are_found_by_folder_and_session() {
        let dir = scratch("locate");
        assert_eq!(sessions_database(&dir, "opencode.db"), None);
        fs::write(dir.join("opencode.db"), "").unwrap();
        assert_eq!(sessions_database(&dir, "opencode.db"), Some(dir.join("opencode.db")));
        assert_eq!(sessions_database(&dir, "kilo.db"), None);
        let session = "17e6c292-7e35-407d-96e6-b8a3c7e89454";
        assert_eq!(antigravity_database(&dir, session), None);
        fs::create_dir_all(dir.join("conversations")).unwrap();
        fs::write(dir.join("conversations").join(format!("{session}.db")), "").unwrap();
        assert_eq!(antigravity_database(&dir, session), Some(dir.join("conversations").join(format!("{session}.db"))));
        assert_eq!(antigravity_database(&dir, "../x"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_kinds_that_read_a_database_are_added_and_none_of_them_has_a_text_log() {
        use super::super::{has_text_log, reports_tokens, supports};
        for kind in [AgentKind::Opencode, AgentKind::Kilo, AgentKind::Antigravity] {
            assert!(supports(kind) && reports_tokens(kind) && !has_text_log(kind));
        }
        for kind in [AgentKind::Cursor, AgentKind::Grok, AgentKind::Kimi, AgentKind::Kiro, AgentKind::Terminal] {
            assert!(!supports(kind));
        }
    }
}
