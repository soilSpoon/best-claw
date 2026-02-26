use std::path::{Path, PathBuf};

use crate::app::pairing_store::{get_or_create_pending_pairing_code, load_pairing_file};

use super::ports::{AccessDecision, SecurityPolicyPort};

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
                event_log: Some(format!("pairing requested from {sender_text_id} with code {code}")),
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
