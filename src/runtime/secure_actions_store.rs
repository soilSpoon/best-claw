use std::{
    fs,
    path::{Path, PathBuf},
};

use rand::RngCore;

use crate::{
    core::secure_actions::{SecureGatewayAction, SecureGatewayActionFile, SecureGatewayActionKind},
    runtime::config_files::write_secret_file,
};

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn generate_action_code() -> String {
    let mut bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{:08x}", u32::from_le_bytes(bytes))
}

fn load_secure_actions_file(path: &Path) -> Result<SecureGatewayActionFile, String> {
    if !path.exists() {
        return Ok(SecureGatewayActionFile::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("failed reading {}: {err}", path.display()))?;
    toml::from_str(&raw).map_err(|err| format!("failed parsing {}: {err}", path.display()))
}

fn save_secure_actions_file(path: &Path, payload: &SecureGatewayActionFile) -> Result<(), String> {
    let raw = toml::to_string(payload)
        .map_err(|err| format!("failed serializing secure actions file: {err}"))?;
    write_secret_file(path, &raw)
}

pub(crate) struct FileSecureActionsStore {
    path: PathBuf,
}

impl FileSecureActionsStore {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub(crate) fn queue_skill_add_template(
        &self,
        name: &str,
        sender_id: i64,
        chat_id: &str,
    ) -> Result<SecureGatewayAction, String> {
        let mut payload = load_secure_actions_file(&self.path)?;
        let action = SecureGatewayAction {
            code: generate_action_code(),
            kind: SecureGatewayActionKind::SkillAddTemplate {
                name: name.to_string(),
            },
            requested_by_sender_id: sender_id,
            requested_in_chat_id: chat_id.to_string(),
            created_at_epoch_secs: now_epoch_secs(),
        };
        payload.pending.push(action.clone());
        save_secure_actions_file(&self.path, &payload)?;
        Ok(action)
    }

    pub(crate) fn list_pending(&self) -> Result<Vec<SecureGatewayAction>, String> {
        let payload = load_secure_actions_file(&self.path)?;
        Ok(payload.pending)
    }

    pub(crate) fn take_pending_by_code(
        &self,
        code: &str,
    ) -> Result<Option<SecureGatewayAction>, String> {
        let mut payload = load_secure_actions_file(&self.path)?;
        let index = match payload.pending.iter().position(|entry| entry.code == code) {
            Some(value) => value,
            None => return Ok(None),
        };
        let action = payload.pending.remove(index);
        save_secure_actions_file(&self.path, &payload)?;
        Ok(Some(action))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::core::secure_actions::SecureGatewayActionKind;

    use super::{FileSecureActionsStore, load_secure_actions_file};

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "best-claw-secure-actions-{name}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn queue_list_and_take_pending_actions() {
        let path = unique_temp_path("queue-list-take");
        let store = FileSecureActionsStore::new(path.clone());

        let queued = store
            .queue_skill_add_template("planner", 101, "chat-a")
            .expect("queue action");

        let pending = store.list_pending().expect("list pending");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0], queued);
        assert_eq!(
            pending[0].kind,
            SecureGatewayActionKind::SkillAddTemplate {
                name: "planner".to_string()
            }
        );

        let taken = store
            .take_pending_by_code(&queued.code)
            .expect("take pending action")
            .expect("action must exist");
        assert_eq!(taken, queued);

        let after = load_secure_actions_file(&path).expect("load after take");
        assert!(after.pending.is_empty());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn take_pending_by_code_returns_none_for_unknown_code() {
        let path = unique_temp_path("take-missing");
        let store = FileSecureActionsStore::new(path.clone());
        store
            .queue_skill_add_template("planner", 202, "chat-b")
            .expect("queue action");

        let missing = store
            .take_pending_by_code("deadbeef")
            .expect("take by unknown code");
        assert!(missing.is_none());

        let pending = store.list_pending().expect("list pending");
        assert_eq!(pending.len(), 1);

        let _ = fs::remove_file(path);
    }
}
