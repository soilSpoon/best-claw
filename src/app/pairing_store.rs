use std::{fs, path::Path};

use rand::RngCore;

use crate::domain::{
    PairingFile, TelegramPendingPairing, approve_pairing_code as approve_pairing_payload,
};

fn write_private_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    fs::write(path, content).map_err(|err| format!("failed writing {}: {err}", path.display()))
}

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
    write_private_file(path, &raw)
}

fn generate_pairing_code() -> String {
    let mut bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{:08x}", u32::from_le_bytes(bytes))
}

pub(crate) fn get_or_create_pending_pairing_code(
    path: &Path,
    sender_id: i64,
    chat_id: &str,
) -> Result<String, String> {
    let mut payload = load_pairing_file(path)?;
    if let Some(existing) = payload
        .telegram
        .pending
        .iter()
        .find(|entry| entry.sender_id == sender_id)
    {
        return Ok(existing.code.clone());
    }

    let code = generate_pairing_code();
    payload.telegram.pending.push(TelegramPendingPairing {
        code: code.clone(),
        sender_id,
        chat_id: chat_id.to_string(),
        created_at_epoch_secs: now_epoch_secs(),
    });
    save_pairing_file(path, &payload)?;
    Ok(code)
}

pub(super) fn approve_pairing_code(path: &Path, code: &str) -> Result<Option<i64>, String> {
    let mut payload = load_pairing_file(path)?;
    let approved = approve_pairing_payload(&mut payload, code);
    if approved.is_none() {
        return Ok(None);
    }
    save_pairing_file(path, &payload)?;
    Ok(approved)
}
