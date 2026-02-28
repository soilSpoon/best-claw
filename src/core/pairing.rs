use serde::{Deserialize, Serialize};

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
    if payload.telegram.pending.is_empty() {
        return "No pending telegram pairing requests.".to_string();
    }

    payload
        .telegram
        .pending
        .iter()
        .map(|entry| {
            format!(
                "code={} sender_id={} chat_id={}",
                entry.code, entry.sender_id, entry.chat_id
            )
        })
        .collect::<Vec<String>>()
        .join("\n")
}
