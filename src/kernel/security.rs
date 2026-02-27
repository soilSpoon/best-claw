use std::path::{Path, PathBuf};

use crate::app::pairing_store::{get_or_create_pending_pairing_code, load_pairing_file};

use super::{AccessDecision, SecurityPolicyPort};

pub struct TelegramSecurityPolicy {
    pub dm_policy: String,
    pub allowlist_users: Vec<String>,
    pub pairing_path: PathBuf,
}

impl TelegramSecurityPolicy {
    pub fn new(dm_policy: String, allowlist_users: Vec<String>, pairing_path: PathBuf) -> Self {
        Self {
            dm_policy,
            allowlist_users,
            pairing_path,
        }
    }

    fn pairing_path(&self) -> &Path {
        &self.pairing_path
    }
}

impl SecurityPolicyPort for TelegramSecurityPolicy {
    fn evaluate_sender(
        &self,
        sender_id: i64,
        sender_text_id: &str,
        chat_id: &str,
    ) -> Result<AccessDecision, String> {
        let sender_allowed = if self.dm_policy.trim() == "pairing" {
            let payload = load_pairing_file(self.pairing_path())?;
            payload.telegram.approved_ids.contains(&sender_id)
        } else {
            self.allowlist_users.iter().any(|id| id == sender_text_id)
        };

        if !sender_allowed && self.dm_policy.trim() == "pairing" {
            let code = get_or_create_pending_pairing_code(self.pairing_path(), sender_id, chat_id)?;
            let notice = format!(
                "best-claw: 아직 승인되지 않았어요.\n\nYour Telegram user id: {sender_id}\nPairing code: {code}\n\n관리자에게 아래 명령으로 승인 요청하세요:\nbest-claw pairing approve {code}"
            );
            return Ok(AccessDecision {
                allowed: false,
                user_notice: Some(notice),
                event_log: Some(format!(
                    "pairing requested from {sender_text_id} with code {code}"
                )),
            });
        }

        if !sender_allowed && !self.allowlist_users.is_empty() {
            return Ok(AccessDecision {
                allowed: false,
                user_notice: None,
                event_log: Some(format!("blocked message from {sender_text_id}")),
            });
        }

        Ok(AccessDecision {
            allowed: true,
            user_notice: None,
            event_log: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::kernel::SecurityPolicyPort;

    use super::TelegramSecurityPolicy;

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

    fn pairing_policy(path: PathBuf) -> TelegramSecurityPolicy {
        TelegramSecurityPolicy::new("pairing".to_string(), Vec::new(), path)
    }

    #[test]
    fn pairing_mode_blocks_unapproved_sender_with_notice() {
        let path = unique_temp_path("security-pairing-block");
        let policy = pairing_policy(path.clone());

        let decision = policy
            .evaluate_sender(123, "user123", "chat-1")
            .expect("evaluate sender");

        assert!(!decision.allowed);
        let notice = decision.user_notice.expect("notice");
        assert!(notice.contains("Your Telegram user id: 123"));
        assert!(notice.contains("Pairing code:"));
        assert!(
            decision
                .event_log
                .expect("event log")
                .contains("pairing requested from user123 with code")
        );

        let _ = fs::remove_file(path);
    }

    #[test]
    fn pairing_mode_allows_approved_sender() {
        let path = unique_temp_path("security-pairing-allow");
        fs::write(&path, "[telegram]\napproved_ids = [321]\npending = []\n")
            .expect("write pairing file");
        let policy = pairing_policy(path.clone());

        let decision = policy
            .evaluate_sender(321, "user321", "chat-2")
            .expect("evaluate sender");

        assert!(decision.allowed);
        assert!(decision.user_notice.is_none());
        assert!(decision.event_log.is_none());

        let _ = fs::remove_file(path);
    }

    #[test]
    fn allowlist_mode_blocks_sender_not_on_list() {
        let path = unique_temp_path("security-allowlist-block");
        let policy = TelegramSecurityPolicy::new(
            "allowlist".to_string(),
            vec!["allowed-user".to_string()],
            path,
        );

        let decision = policy
            .evaluate_sender(1, "blocked-user", "chat")
            .expect("evaluate sender");

        assert!(!decision.allowed);
        assert!(decision.user_notice.is_none());
        assert_eq!(
            decision.event_log.as_deref(),
            Some("blocked message from blocked-user")
        );
    }

    #[test]
    fn allowlist_mode_allows_sender_on_list() {
        let path = unique_temp_path("security-allowlist-allow");
        let policy = TelegramSecurityPolicy::new(
            "allowlist".to_string(),
            vec!["allowed-user".to_string()],
            path,
        );

        let decision = policy
            .evaluate_sender(1, "allowed-user", "chat")
            .expect("evaluate sender");

        assert!(decision.allowed);
        assert!(decision.user_notice.is_none());
        assert!(decision.event_log.is_none());
    }
}
