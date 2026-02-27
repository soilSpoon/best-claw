use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, params};

use super::skills::SkillDescriptor;

#[derive(Debug, Clone)]
pub(super) struct ThreadHandle {
    pub thread_id: String,
}

#[derive(Debug, Clone)]
pub(super) struct HistorySlice {
    pub summary: Option<String>,
    pub recent: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub(super) struct StatusSnapshot {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub context_window: u32,
    pub pressure_percent: f64,
    pub pressure_label: String,
    pub compaction_count: i64,
}

#[derive(Debug, Clone)]
pub(super) struct CompactConfig {
    pub max_history_messages: usize,
    pub token_threshold_ratio: f64,
    pub max_source_chars: usize,
    pub max_summary_chars: usize,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            max_history_messages: 200,
            token_threshold_ratio: 0.7,
            max_source_chars: 12_000,
            max_summary_chars: 2_000,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct SkillRecord {
    pub skill_name: String,
    pub version: Option<String>,
    pub source: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SqliteMemoryStore {
    db_path: PathBuf,
}

impl SqliteMemoryStore {
    #[cfg(test)]
    fn open_for_test(db_path: PathBuf) -> Result<Self, String> {
        let store = Self { db_path };
        store.init_schema()?;
        Ok(store)
    }
}

impl SqliteMemoryStore {
    pub fn open_default() -> Result<Self, String> {
        let home = dirs::home_dir().ok_or_else(|| "HOME is not set".to_string())?;
        let base = home.join(".best-claw");
        std::fs::create_dir_all(&base)
            .map_err(|err| format!("failed creating {}: {err}", base.display()))?;
        let db_path = base.join("memory.db");
        let store = Self { db_path };
        store.init_schema()?;
        Ok(store)
    }

    fn open_connection(&self) -> Result<Connection, String> {
        Connection::open(&self.db_path)
            .map_err(|err| format!("failed opening {}: {err}", self.db_path.display()))
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.open_connection()?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS sessions (
              id TEXT PRIMARY KEY,
              user_id TEXT NOT NULL,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS threads (
              id TEXT PRIMARY KEY,
              session_id TEXT NOT NULL,
              channel TEXT NOT NULL,
              external_thread_id TEXT,
              created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
              id INTEGER PRIMARY KEY AUTOINCREMENT,
              thread_id TEXT NOT NULL,
              role TEXT NOT NULL,
              content TEXT NOT NULL,
              is_summary INTEGER NOT NULL DEFAULT 0,
              metadata TEXT,
              created_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_messages_thread_time ON messages(thread_id, created_at);

            CREATE TABLE IF NOT EXISTS usage_stats (
              thread_id TEXT PRIMARY KEY,
              input_tokens INTEGER NOT NULL DEFAULT 0,
              output_tokens INTEGER NOT NULL DEFAULT 0,
              total_tokens INTEGER NOT NULL DEFAULT 0,
              updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS skills_registry (
              skill_name TEXT PRIMARY KEY,
              version TEXT,
              source TEXT,
              enabled INTEGER NOT NULL DEFAULT 1,
              updated_at INTEGER NOT NULL
            );
            ",
        )
        .map_err(|err| format!("failed initializing sqlite schema: {err}"))?;
        Ok(())
    }

    pub fn get_or_create_thread(
        &self,
        user_id: &str,
        channel: &str,
        external_thread_id: &str,
        now_epoch: i64,
    ) -> Result<ThreadHandle, String> {
        let conn = self.open_connection()?;
        let session_id = format!("tg:user:{user_id}");
        let thread_id = format!("tg:chat:{external_thread_id}");

        conn.execute(
            "
            INSERT INTO sessions (id, user_id, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?3)
            ON CONFLICT(id) DO UPDATE SET updated_at = excluded.updated_at
            ",
            params![session_id, user_id, now_epoch],
        )
        .map_err(|err| format!("failed upserting session: {err}"))?;

        conn.execute(
            "
            INSERT INTO threads (id, session_id, channel, external_thread_id, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?5)
            ON CONFLICT(id) DO UPDATE SET updated_at = excluded.updated_at
            ",
            params![thread_id, format!("tg:user:{user_id}"), channel, external_thread_id, now_epoch],
        )
        .map_err(|err| format!("failed upserting thread: {err}"))?;

        Ok(ThreadHandle { thread_id })
    }

    pub fn insert_message(
        &self,
        thread_id: &str,
        role: &str,
        content: &str,
        is_summary: bool,
        metadata_json: Option<&str>,
        created_at: i64,
    ) -> Result<(), String> {
        let conn = self.open_connection()?;
        let is_summary_i64 = if is_summary { 1_i64 } else { 0_i64 };
        conn.execute(
            "
            INSERT INTO messages (thread_id, role, content, is_summary, metadata, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![
                thread_id,
                role,
                content,
                is_summary_i64,
                metadata_json,
                created_at
            ],
        )
        .map_err(|err| format!("failed inserting message: {err}"))?;
        Ok(())
    }

    pub fn load_history_slice(
        &self,
        thread_id: &str,
        keep_recent_tokens: u32,
    ) -> Result<HistorySlice, String> {
        let conn = self.open_connection()?;
        let mut stmt = conn
            .prepare(
                "
                SELECT role, content, is_summary
                FROM messages
                WHERE thread_id = ?1
                ORDER BY created_at ASC, id ASC
                ",
            )
            .map_err(|err| format!("failed preparing message query: {err}"))?;

        let rows = stmt
            .query_map(params![thread_id], |row| {
                let role: String = row.get(0)?;
                let content: String = row.get(1)?;
                let is_summary: i64 = row.get(2)?;
                Ok((role, content, is_summary == 1))
            })
            .map_err(|err| format!("failed querying messages: {err}"))?;

        let mut all = Vec::new();
        for row in rows {
            let entry = row.map_err(|err| format!("failed reading message row: {err}"))?;
            all.push(entry);
        }

        let mut summary: Option<String> = None;
        let mut non_summary: Vec<(String, String)> = Vec::new();
        for (role, content, is_summary) in all {
            if is_summary {
                summary = Some(content);
            } else {
                non_summary.push((role, content));
            }
        }

        let mut recent_rev: Vec<(String, String)> = Vec::new();
        let mut used_tokens: u32 = 0;
        for (role, content) in non_summary.iter().rev() {
            let t = estimate_tokens(content);
            if used_tokens.saturating_add(t) > keep_recent_tokens && !recent_rev.is_empty() {
                break;
            }
            used_tokens = used_tokens.saturating_add(t);
            recent_rev.push((role.clone(), content.clone()));
        }
        recent_rev.reverse();

        Ok(HistorySlice {
            summary,
            recent: recent_rev,
        })
    }

    pub fn update_usage(
        &self,
        thread_id: &str,
        estimated_input_tokens: u32,
        provider_prompt_tokens: u32,
        provider_completion_tokens: u32,
        now_epoch: i64,
    ) -> Result<(), String> {
        let conn = self.open_connection()?;
        let input = if provider_prompt_tokens > 0 {
            provider_prompt_tokens
        } else {
            estimated_input_tokens
        };
        let output = provider_completion_tokens;
        let total = input.saturating_add(output);

        conn.execute(
            "
            INSERT INTO usage_stats (thread_id, input_tokens, output_tokens, total_tokens, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(thread_id) DO UPDATE SET
                input_tokens = usage_stats.input_tokens + excluded.input_tokens,
                output_tokens = usage_stats.output_tokens + excluded.output_tokens,
                total_tokens = usage_stats.total_tokens + excluded.total_tokens,
                updated_at = excluded.updated_at
            ",
            params![
                thread_id,
                i64::from(input),
                i64::from(output),
                i64::from(total),
                now_epoch
            ],
        )
        .map_err(|err| format!("failed updating usage stats: {err}"))?;
        Ok(())
    }

    pub fn sync_skills_registry(&self, skills: &[SkillDescriptor]) -> Result<(), String> {
        if skills.is_empty() {
            return Ok(());
        }

        let mut conn = self.open_connection()?;
        let tx = conn
            .transaction()
            .map_err(|err| format!("failed opening skills transaction: {err}"))?;

        let now = chrono_now_epoch();
        for skill in skills {
            tx.execute(
                "
                INSERT INTO skills_registry (skill_name, version, source, enabled, updated_at)
                VALUES (?1, ?2, ?3, 1, ?4)
                ON CONFLICT(skill_name) DO UPDATE SET
                    version = excluded.version,
                    source = excluded.source,
                    updated_at = excluded.updated_at
                ",
                params![skill.name, skill.version, skill.source, now],
            )
            .map_err(|err| format!("failed upserting skill {}: {err}", skill.name))?;
        }

        tx.commit()
            .map_err(|err| format!("failed committing skills transaction: {err}"))?;
        Ok(())
    }

    pub fn enabled_skills(&self) -> Result<Vec<SkillRecord>, String> {
        let conn = self.open_connection()?;
        let mut stmt = conn
            .prepare(
                "
                SELECT skill_name, version, source, enabled
                FROM skills_registry
                WHERE enabled = 1
                ORDER BY skill_name ASC
                ",
            )
            .map_err(|err| format!("failed preparing enabled skills query: {err}"))?;

        let rows = stmt
            .query_map([], |row| {
                let enabled: i64 = row.get(3)?;
                Ok(SkillRecord {
                    skill_name: row.get(0)?,
                    version: row.get(1)?,
                    source: row.get(2)?,
                    enabled: enabled != 0,
                })
            })
            .map_err(|err| format!("failed querying enabled skills: {err}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|err| format!("failed reading enabled skill row: {err}"))?);
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn set_skill_enabled(&self, skill_name: &str, enabled: bool) -> Result<(), String> {
        let conn = self.open_connection()?;
        let enabled_i64 = if enabled { 1_i64 } else { 0_i64 };

        conn.execute(
            "
            INSERT INTO skills_registry (skill_name, version, source, enabled, updated_at)
            VALUES (?1, NULL, NULL, ?2, ?3)
            ON CONFLICT(skill_name) DO UPDATE SET
                enabled = excluded.enabled,
                updated_at = excluded.updated_at
            ",
            params![skill_name, enabled_i64, chrono_now_epoch()],
        )
        .map_err(|err| format!("failed setting skill enabled state: {err}"))?;

        Ok(())
    }

    pub fn compact_thread_if_needed<F>(
        &self,
        thread_id: &str,
        keep_recent_tokens: u32,
        context_window: u32,
        cfg: &CompactConfig,
        summarizer: F,
    ) -> Result<bool, String>
    where
        F: FnOnce(&str) -> Result<String, String>,
    {
        let mut conn = self.open_connection()?;
        let messages: Vec<(i64, String, String)> = {
            let mut stmt = conn
                .prepare(
                    "
                    SELECT id, role, content
                    FROM messages
                    WHERE thread_id = ?1 AND is_summary = 0
                    ORDER BY created_at ASC, id ASC
                    ",
                )
                .map_err(|err| format!("failed preparing compaction query: {err}"))?;

            let rows = stmt
                .query_map(params![thread_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|err| format!("failed querying compaction rows: {err}"))?;

            let mut messages: Vec<(i64, String, String)> = Vec::new();
            for row in rows {
                messages.push(row.map_err(|err| format!("failed reading compaction row: {err}"))?);
            }
            messages
        };

        if messages.is_empty() {
            return Ok(false);
        }

        let total_tokens: u32 = messages
            .iter()
            .map(|(_, _, content)| estimate_tokens(content))
            .fold(0_u32, |acc, v| acc.saturating_add(v));

        let token_trigger = total_tokens
            > ((f64::from(context_window) * cfg.token_threshold_ratio).max(0.0) as u32);
        let count_trigger = messages.len() > cfg.max_history_messages;
        if !token_trigger && !count_trigger {
            return Ok(false);
        }

        let mut recent_tokens = 0_u32;
        let mut cut = messages.len();
        for (idx, (_, _, content)) in messages.iter().enumerate().rev() {
            let t = estimate_tokens(content);
            if recent_tokens.saturating_add(t) > keep_recent_tokens && idx < messages.len() - 1 {
                cut = idx + 1;
                break;
            }
            recent_tokens = recent_tokens.saturating_add(t);
            if idx == 0 {
                cut = 0;
                break;
            }
        }

        if cut == 0 || cut >= messages.len() {
            return Ok(false);
        }

        let old_segment = &messages[..cut];
        let old_ids: Vec<i64> = old_segment.iter().map(|(id, _, _)| *id).collect();
        let mut source = String::new();
        for (_, role, content) in old_segment {
            source.push_str(&role.to_uppercase());
            source.push_str(": ");
            source.push_str(content.trim());
            source.push('\n');
        }
        source = truncate_chars(&source, cfg.max_source_chars);

        let mut summary = summarizer(&source)?;
        summary = truncate_chars(&summary, cfg.max_summary_chars);

        let tx = conn
            .transaction()
            .map_err(|err| format!("failed opening compaction transaction: {err}"))?;

        for id in old_ids {
            tx.execute("DELETE FROM messages WHERE id = ?1", params![id])
                .map_err(|err| format!("failed deleting old message: {err}"))?;
        }

        tx.execute(
            "
            INSERT INTO messages (thread_id, role, content, is_summary, metadata, created_at)
            VALUES (?1, 'summary', ?2, 1, ?3, ?4)
            ",
            params![
                thread_id,
                format!("[Compaction summary]\n{}", summary),
                Some(format!("{{\"compacted_count\":{}}}", old_segment.len())),
                chrono_now_epoch()
            ],
        )
        .map_err(|err| format!("failed inserting summary message: {err}"))?;

        tx.commit()
            .map_err(|err| format!("failed committing compaction transaction: {err}"))?;

        Ok(true)
    }

    pub fn thread_status(
        &self,
        thread_id: &str,
        context_window: u32,
    ) -> Result<StatusSnapshot, String> {
        let conn = self.open_connection()?;

        let mut input_tokens = 0_i64;
        let mut output_tokens = 0_i64;
        let mut total_tokens = 0_i64;

        let mut usage_stmt = conn
            .prepare(
                "
                SELECT input_tokens, output_tokens, total_tokens
                FROM usage_stats
                WHERE thread_id = ?1
                ",
            )
            .map_err(|err| format!("failed preparing usage query: {err}"))?;

        let usage_row = usage_stmt.query_row(params![thread_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        });

        if let Ok((i, o, t)) = usage_row {
            input_tokens = i;
            output_tokens = o;
            total_tokens = t;
        }

        let mut comp_stmt = conn
            .prepare(
                "
                SELECT COUNT(*)
                FROM messages
                WHERE thread_id = ?1 AND is_summary = 1
                ",
            )
            .map_err(|err| format!("failed preparing compaction query: {err}"))?;

        let compaction_count: i64 = comp_stmt
            .query_row(params![thread_id], |row| row.get(0))
            .unwrap_or(0);

        let pressure_percent = if context_window == 0 {
            0.0
        } else {
            ((total_tokens as f64 / f64::from(context_window)) * 100.0).min(100.0)
        };

        let pressure_label = if pressure_percent > 85.0 {
            "critical"
        } else if pressure_percent > 70.0 {
            "high"
        } else if pressure_percent > 50.0 {
            "medium"
        } else {
            "low"
        }
        .to_string();

        Ok(StatusSnapshot {
            input_tokens,
            output_tokens,
            total_tokens,
            context_window,
            pressure_percent: (pressure_percent * 10.0).round() / 10.0,
            pressure_label,
            compaction_count,
        })
    }
}

pub(super) fn resolve_context_window(_model: &str) -> u32 {
    128_000
}

pub(super) fn keep_recent_tokens_for_window(context_window: u32) -> u32 {
    (20_000_u32).min(((context_window as f64) * 0.25) as u32)
}

pub(super) fn estimate_tokens(text: &str) -> u32 {
    ((text.chars().count() as u32) / 4).saturating_add(4)
}

fn chrono_now_epoch() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => 0,
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    input.chars().take(max_chars).collect::<String>()
}

pub(super) fn build_turn_text_with_history(
    history: Option<&HistorySlice>,
    current_user_text: &str,
    system_prompt: &str,
    context_window: u32,
) -> String {
    let assembly_target = ((context_window as f64) * 0.90) as u32;

    let (summary, mut recent) = if let Some(h) = history {
        (h.summary.clone(), h.recent.clone())
    } else {
        (None, Vec::new())
    };

    loop {
        let mut out = String::new();

        if let Some(summary_text) = &summary {
            out.push_str("[history_summary]\n");
            out.push_str(summary_text);
            out.push_str("\n[/history_summary]\n\n");
        }

        if !recent.is_empty() {
            out.push_str("[history_recent]\n");
            for (role, content) in &recent {
                out.push_str("[history_turn role=");
                out.push_str(role);
                out.push_str("]\n");
                out.push_str(content);
                out.push_str("\n[/history_turn]\n");
            }
            out.push_str("[/history_recent]\n\n");
        }

        out.push_str("[current_turn]\n");
        out.push_str(current_user_text);
        out.push_str("\n[/current_turn]");

        let estimate = estimate_tokens(system_prompt).saturating_add(estimate_tokens(&out));
        if estimate <= assembly_target || recent.is_empty() {
            return out;
        }

        recent.remove(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_store() -> SqliteMemoryStore {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut path = std::env::temp_dir();
        path.push(format!(
            "best_claw_memory_test_{}_{}.db",
            std::process::id(),
            seq
        ));
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }
        SqliteMemoryStore::open_for_test(path).expect("open test sqlite store")
    }

    #[test]
    fn estimate_tokens_basics() {
        assert_eq!(estimate_tokens(""), 4);
        assert_eq!(estimate_tokens("abcd"), 5);
        assert_eq!(estimate_tokens("abcdefgh"), 6);
    }

    #[test]
    fn keep_recent_tokens_clamps() {
        assert_eq!(keep_recent_tokens_for_window(4_000), 1_000);
        assert_eq!(keep_recent_tokens_for_window(200_000), 20_000);
    }

    #[test]
    fn build_turn_text_without_history() {
        let rendered = build_turn_text_with_history(None, "hello", "system", 128_000);
        assert!(rendered.contains("[current_turn]"));
        assert!(rendered.contains("hello"));
        assert!(!rendered.contains("[history_summary]"));
        assert!(!rendered.contains("[history_recent]"));
    }

    #[test]
    fn build_turn_text_with_summary_and_recent() {
        let history = HistorySlice {
            summary: Some("summary text".to_string()),
            recent: vec![
                ("user".to_string(), "first".to_string()),
                ("assistant".to_string(), "second".to_string()),
            ],
        };
        let rendered = build_turn_text_with_history(Some(&history), "now", "system", 128_000);
        assert!(rendered.contains("[history_summary]"));
        assert!(rendered.contains("summary text"));
        assert!(rendered.contains("[history_recent]"));
        assert!(rendered.contains("[history_turn role=user]"));
        assert!(rendered.contains("first"));
        assert!(rendered.contains("[history_turn role=assistant]"));
        assert!(rendered.contains("second"));
        assert!(rendered.contains("[current_turn]"));
    }

    #[test]
    fn get_or_create_thread_is_idempotent() {
        let store = temp_store();
        let t1 = store
            .get_or_create_thread("123", "telegram", "456", 1_000)
            .expect("create thread 1");
        let t2 = store
            .get_or_create_thread("123", "telegram", "456", 2_000)
            .expect("create thread 2");
        assert_eq!(t1.thread_id, "tg:chat:456");
        assert_eq!(t1.thread_id, t2.thread_id);
    }

    #[test]
    fn load_history_slice_returns_latest_summary_and_recent_non_summary() {
        let store = temp_store();
        let thread = store
            .get_or_create_thread("42", "telegram", "chat-a", 1)
            .expect("thread");

        store
            .insert_message(&thread.thread_id, "user", "u1", false, None, 10)
            .expect("insert user1");
        store
            .insert_message(&thread.thread_id, "summary", "s1", true, None, 11)
            .expect("insert summary1");
        store
            .insert_message(&thread.thread_id, "assistant", "a1", false, None, 12)
            .expect("insert assistant1");
        store
            .insert_message(&thread.thread_id, "summary", "s2", true, None, 13)
            .expect("insert summary2");

        let slice = store
            .load_history_slice(&thread.thread_id, 10_000)
            .expect("load history slice");
        assert_eq!(slice.summary.as_deref(), Some("s2"));
        assert_eq!(slice.recent.len(), 2);
        assert_eq!(slice.recent[0], ("user".to_string(), "u1".to_string()));
        assert_eq!(slice.recent[1], ("assistant".to_string(), "a1".to_string()));
    }

    #[test]
    fn update_usage_accumulates_and_prefers_provider_prompt_tokens() {
        let store = temp_store();
        let thread = store
            .get_or_create_thread("1", "telegram", "chat-b", 1)
            .expect("thread");

        store
            .update_usage(&thread.thread_id, 100, 0, 10, 1)
            .expect("update usage1");
        store
            .update_usage(&thread.thread_id, 999, 20, 5, 2)
            .expect("update usage2");

        let conn = store.open_connection().expect("open conn");
        let (input, output, total): (i64, i64, i64) = conn
            .query_row(
                "SELECT input_tokens, output_tokens, total_tokens FROM usage_stats WHERE thread_id = ?1",
                params![thread.thread_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("query usage row");

        assert_eq!(input, 120);
        assert_eq!(output, 15);
        assert_eq!(total, 135);
    }

    #[test]
    fn compact_thread_returns_error_when_summarizer_fails() {
        let store = temp_store();
        let thread = store
            .get_or_create_thread("5", "telegram", "chat-c", 1)
            .expect("thread");

        for i in 0..7 {
            store
                .insert_message(
                    &thread.thread_id,
                    "user",
                    &format!("message-{i}"),
                    false,
                    None,
                    100 + i,
                )
                .expect("insert message");
        }

        let cfg = CompactConfig {
            max_history_messages: 5,
            token_threshold_ratio: 0.99,
            max_source_chars: 12_000,
            max_summary_chars: 2_000,
        };

        let err = store
            .compact_thread_if_needed(&thread.thread_id, 20, 128_000, &cfg, |_source| {
                Err("summary failed".to_string())
            })
            .expect_err("compaction should fail when summarizer fails");
        assert!(err.contains("summary failed"));

        let conn = store.open_connection().expect("open conn");
        let summary_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE thread_id = ?1 AND is_summary = 1",
                params![thread.thread_id],
                |row| row.get(0),
            )
            .expect("query summary count");
        assert_eq!(summary_count, 0);
    }

    #[test]
    fn compact_thread_uses_llm_summary_text_when_available() {
        let store = temp_store();
        let thread = store
            .get_or_create_thread("8", "telegram", "chat-e", 1)
            .expect("thread");

        for i in 0..8 {
            store
                .insert_message(
                    &thread.thread_id,
                    "assistant",
                    &format!("turn-{i}"),
                    false,
                    None,
                    200 + i,
                )
                .expect("insert message");
        }

        let cfg = CompactConfig {
            max_history_messages: 5,
            token_threshold_ratio: 0.99,
            max_source_chars: 12_000,
            max_summary_chars: 2_000,
        };

        let compacted = store
            .compact_thread_if_needed(&thread.thread_id, 20, 128_000, &cfg, |_source| {
                Ok("llm summary body".to_string())
            })
            .expect("compact thread");
        assert!(compacted);

        let conn = store.open_connection().expect("open conn");
        let summary_content: String = conn
            .query_row(
                "SELECT content FROM messages WHERE thread_id = ?1 AND is_summary = 1",
                params![thread.thread_id],
                |row| row.get(0),
            )
            .expect("summary content");
        assert!(summary_content.contains("llm summary body"));
    }

    #[test]
    fn skills_registry_sync_and_enable_state_work() {
        let store = temp_store();

        let initial = vec![SkillDescriptor {
            name: "calendar".to_string(),
            version: "1".to_string(),
            source: "profile/skills/calendar.md".to_string(),
        }];
        store
            .sync_skills_registry(&initial)
            .expect("sync initial skills");

        let enabled = store.enabled_skills().expect("enabled skills");
        assert_eq!(enabled.len(), 1);
        assert_eq!(enabled[0].skill_name, "calendar");
        assert_eq!(enabled[0].version.as_deref(), Some("1"));
        assert_eq!(
            enabled[0].source.as_deref(),
            Some("profile/skills/calendar.md")
        );

        store
            .set_skill_enabled("calendar", false)
            .expect("disable skill");
        assert!(
            store
                .enabled_skills()
                .expect("enabled after disable")
                .is_empty()
        );

        let upgraded = vec![SkillDescriptor {
            name: "calendar".to_string(),
            version: "2".to_string(),
            source: "profile/skills/calendar-v2.md".to_string(),
        }];
        store
            .sync_skills_registry(&upgraded)
            .expect("sync upgraded skills");

        assert!(store.enabled_skills().expect("still disabled").is_empty());

        store
            .set_skill_enabled("calendar", true)
            .expect("enable skill");
        let enabled_again = store.enabled_skills().expect("enabled again");
        assert_eq!(enabled_again.len(), 1);
        assert_eq!(enabled_again[0].version.as_deref(), Some("2"));
        assert_eq!(
            enabled_again[0].source.as_deref(),
            Some("profile/skills/calendar-v2.md")
        );
    }

    #[test]
    fn thread_status_reports_pressure_and_compaction_count() {
        let store = temp_store();
        let thread = store
            .get_or_create_thread("7", "telegram", "chat-d", 1)
            .expect("thread");

        store
            .update_usage(&thread.thread_id, 0, 60_000, 0, 1)
            .expect("update usage");
        store
            .insert_message(&thread.thread_id, "summary", "summary-1", true, None, 2)
            .expect("insert summary 1");
        store
            .insert_message(&thread.thread_id, "summary", "summary-2", true, None, 3)
            .expect("insert summary 2");

        let snapshot = store
            .thread_status(&thread.thread_id, 100_000)
            .expect("status snapshot");

        assert_eq!(snapshot.input_tokens, 60_000);
        assert_eq!(snapshot.output_tokens, 0);
        assert_eq!(snapshot.total_tokens, 60_000);
        assert_eq!(snapshot.pressure_label, "medium");
        assert_eq!(snapshot.compaction_count, 2);
    }
}
