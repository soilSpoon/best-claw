use serde::{Deserialize, Serialize};

pub(crate) const PAIRING_PENDING_TTL_SECS: u64 = 15 * 60;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PairingFile {
    pub telegram: PairingTelegramSection,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PairingTelegramSection {
    #[serde(default)]
    pub approved_ids: Vec<i64>,
    #[serde(default)]
    pub pending: Vec<TelegramPendingPairing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TelegramPendingPairing {
    pub code: String,
    pub sender_id: i64,
    pub chat_id: String,
    pub created_at_epoch_secs: u64,
}

pub(crate) fn is_pending_pairing_expired(
    entry: &TelegramPendingPairing,
    now_epoch_secs: u64,
) -> bool {
    now_epoch_secs
        >= entry
            .created_at_epoch_secs
            .saturating_add(PAIRING_PENDING_TTL_SECS)
}

pub(crate) fn prune_expired_pending_pairings(
    payload: &mut PairingFile,
    now_epoch_secs: u64,
) -> bool {
    let before = payload.telegram.pending.len();
    payload
        .telegram
        .pending
        .retain(|entry| !is_pending_pairing_expired(entry, now_epoch_secs));
    payload.telegram.pending.len() != before
}

pub(crate) fn approve_pairing_code(payload: &mut PairingFile, code: &str) -> Option<i64> {
    let index = payload
        .telegram
        .pending
        .iter()
        .position(|entry| entry.code == code)?;

    let pending = payload.telegram.pending.remove(index);
    if !payload.telegram.approved_ids.contains(&pending.sender_id) {
        payload.telegram.approved_ids.push(pending.sender_id);
    }

    Some(pending.sender_id)
}

pub(crate) fn format_pairing_pending_lines(payload: &PairingFile) -> String {
    let now_epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);

    let lines = payload
        .telegram
        .pending
        .iter()
        .filter(|entry| !is_pending_pairing_expired(entry, now_epoch_secs))
        .map(|entry| {
            format!(
                "code={} sender_id={} chat_id={}",
                entry.code, entry.sender_id, entry.chat_id
            )
        })
        .collect::<Vec<String>>();

    if lines.is_empty() {
        return "No pending telegram pairing requests.".to_string();
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{
        PAIRING_PENDING_TTL_SECS, PairingFile, PairingTelegramSection, TelegramPendingPairing,
        format_pairing_pending_lines, is_pending_pairing_expired,
    };

    #[test]
    fn format_pairing_pending_lines_omits_expired_entries() {
        let now_epoch_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_secs();

        let payload = PairingFile {
            telegram: PairingTelegramSection {
                approved_ids: vec![],
                pending: vec![
                    TelegramPendingPairing {
                        code: "fresh".to_string(),
                        sender_id: 10,
                        chat_id: "chat-10".to_string(),
                        created_at_epoch_secs: now_epoch_secs,
                    },
                    TelegramPendingPairing {
                        code: "expired".to_string(),
                        sender_id: 11,
                        chat_id: "chat-11".to_string(),
                        created_at_epoch_secs: now_epoch_secs
                            .saturating_sub(PAIRING_PENDING_TTL_SECS + 1),
                    },
                ],
            },
        };

        let rendered = format_pairing_pending_lines(&payload);
        assert!(rendered.contains("code=fresh sender_id=10 chat_id=chat-10"));
        assert!(!rendered.contains("code=expired"));
    }

    #[test]
    fn is_pending_pairing_expired_at_ttl_boundary() {
        let created_at = 100;
        let pending = TelegramPendingPairing {
            code: "abc".to_string(),
            sender_id: 1,
            chat_id: "chat".to_string(),
            created_at_epoch_secs: created_at,
        };

        assert!(!is_pending_pairing_expired(
            &pending,
            created_at + PAIRING_PENDING_TTL_SECS - 1
        ));
        assert!(is_pending_pairing_expired(
            &pending,
            created_at + PAIRING_PENDING_TTL_SECS
        ));
    }
}
