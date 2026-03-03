use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    core::pairing::{
        PairingFile, TelegramPendingPairing, approve_pairing_code as approve_pairing_payload,
        prune_expired_pending_pairings,
    },
    kernel::PairingStorePort,
    runtime::config_files::write_secret_file,
};

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub(crate) fn load_pairing_file(path: &Path) -> Result<PairingFile, String> {
    if !path.exists() {
        return Ok(PairingFile::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("failed reading {}: {err}", path.display()))?;
    toml::from_str(&raw).map_err(|err| format!("failed parsing {}: {err}", path.display()))
}

fn save_pairing_file(path: &Path, payload: &PairingFile) -> Result<(), String> {
    let raw = toml::to_string(payload)
        .map_err(|err| format!("failed serializing pairing file: {err}"))?;
    write_secret_file(path, &raw)
}

fn generate_pairing_code() -> String {
    let bytes: [u8; 4] = rand::random();
    format!("{:08x}", u32::from_le_bytes(bytes))
}

pub(crate) fn get_or_create_pending_pairing_code(
    path: &Path,
    sender_id: i64,
    chat_id: &str,
) -> Result<String, String> {
    let mut payload = load_pairing_file(path)?;
    let now = now_epoch_secs();
    let changed = prune_expired_pending_pairings(&mut payload, now);

    if let Some(existing) = payload
        .telegram
        .pending
        .iter()
        .find(|entry| entry.sender_id == sender_id)
    {
        if changed {
            save_pairing_file(path, &payload)?;
        }
        return Ok(existing.code.clone());
    }

    let code = generate_pairing_code();
    payload.telegram.pending.push(TelegramPendingPairing {
        code: code.clone(),
        sender_id,
        chat_id: chat_id.to_string(),
        created_at_epoch_secs: now,
    });
    save_pairing_file(path, &payload)?;
    Ok(code)
}

pub(crate) fn approve_pairing_code(path: &Path, code: &str) -> Result<Option<i64>, String> {
    let mut payload = load_pairing_file(path)?;
    let now = now_epoch_secs();
    let pruned = prune_expired_pending_pairings(&mut payload, now);
    let approved = approve_pairing_payload(&mut payload, code);
    if approved.is_none() {
        if pruned {
            save_pairing_file(path, &payload)?;
        }
        return Ok(None);
    }
    save_pairing_file(path, &payload)?;
    Ok(approved)
}

pub struct FilePairingStore {
    path: PathBuf,
}

impl FilePairingStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl PairingStorePort for FilePairingStore {
    fn is_sender_approved(&self, sender_id: i64) -> Result<bool, String> {
        let payload = load_pairing_file(self.path())?;
        Ok(payload.telegram.approved_ids.contains(&sender_id))
    }

    fn get_or_create_pending_pairing_code(
        &self,
        sender_id: i64,
        chat_id: &str,
    ) -> Result<String, String> {
        get_or_create_pending_pairing_code(self.path(), sender_id, chat_id)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::{
        core::pairing::PAIRING_PENDING_TTL_SECS,
        runtime::config_files::write_secret_file,
    };

    use super::{approve_pairing_code, get_or_create_pending_pairing_code, load_pairing_file};

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "best-claw-{name}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn load_pairing_file_returns_default_when_missing() {
        let path = unique_temp_path("pairing-missing");
        let payload = load_pairing_file(&path).expect("load default pairing file");
        assert!(payload.telegram.approved_ids.is_empty());
        assert!(payload.telegram.pending.is_empty());
    }

    #[test]
    fn get_or_create_pending_pairing_code_creates_then_reuses_existing_code() {
        let path = unique_temp_path("pairing-create-reuse");
        let first = get_or_create_pending_pairing_code(&path, 101, "chat-a").expect("create code");
        let second =
            get_or_create_pending_pairing_code(&path, 101, "chat-b").expect("reuse existing code");

        assert_eq!(first, second);

        let payload = load_pairing_file(&path).expect("reload pairing file");
        assert_eq!(payload.telegram.pending.len(), 1);
        assert_eq!(payload.telegram.pending[0].sender_id, 101);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn approve_pairing_code_success_persists_and_removes_pending() {
        let path = unique_temp_path("pairing-approve-success");
        let code = get_or_create_pending_pairing_code(&path, 77, "chat-77").expect("create code");

        let approved = approve_pairing_code(&path, &code).expect("approve code");
        assert_eq!(approved, Some(77));

        let payload = load_pairing_file(&path).expect("load after approval");
        assert!(payload.telegram.pending.is_empty());
        assert_eq!(payload.telegram.approved_ids, vec![77]);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn approve_pairing_code_not_found_does_not_change_file() {
        let path = unique_temp_path("pairing-approve-miss");
        write_secret_file(&path, "[telegram]\napproved_ids = [11]\npending = []\n")
            .expect("write initial file");
        let before = fs::read_to_string(&path).expect("read before");

        let approved = approve_pairing_code(&path, "missing-code").expect("approve missing code");
        assert_eq!(approved, None);

        let after = fs::read_to_string(&path).expect("read after");
        assert_eq!(before, after);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn get_or_create_pending_pairing_code_replaces_expired_pending_for_same_sender() {
        let path = unique_temp_path("pairing-expired-recreate");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_secs();
        let expired_created_at = now.saturating_sub(PAIRING_PENDING_TTL_SECS + 1);

        write_secret_file(
            &path,
            &format!(
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"OLDCODE\"\nsender_id = 101\nchat_id = \"chat-old\"\ncreated_at_epoch_secs = {expired_created_at}\n"
            ),
        )
        .expect("write initial file");

        let new_code =
            get_or_create_pending_pairing_code(&path, 101, "chat-new").expect("create replacement code");
        assert_ne!(new_code, "OLDCODE");

        let payload = load_pairing_file(&path).expect("reload pairing file");
        assert_eq!(payload.telegram.pending.len(), 1);
        assert_eq!(payload.telegram.pending[0].sender_id, 101);
        assert_eq!(payload.telegram.pending[0].code, new_code);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn approve_pairing_code_prunes_expired_entries_before_matching() {
        let path = unique_temp_path("pairing-approve-prunes-expired");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_secs();
        let expired_created_at = now.saturating_sub(PAIRING_PENDING_TTL_SECS + 1);

        write_secret_file(
            &path,
            &format!(
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"EXPIRED\"\nsender_id = 9\nchat_id = \"chat-expired\"\ncreated_at_epoch_secs = {expired_created_at}\n"
            ),
        )
        .expect("write initial file");

        let approved = approve_pairing_code(&path, "EXPIRED").expect("approve expired code");
        assert_eq!(approved, None);

        let payload = load_pairing_file(&path).expect("reload pairing file");
        assert!(payload.telegram.pending.is_empty());

        let _ = fs::remove_file(path);
    }
}

