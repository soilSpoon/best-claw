use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum SecureGatewayActionKind {
    SkillAddTemplate { name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SecureGatewayAction {
    pub code: String,
    pub kind: SecureGatewayActionKind,
    pub requested_by_sender_id: i64,
    pub requested_in_chat_id: String,
    pub created_at_epoch_secs: u64,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SecureGatewayActionFile {
    pub pending: Vec<SecureGatewayAction>,
}
