use async_trait::async_trait;
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub channel: String,
    pub user_id: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    Store(String),
}

#[async_trait]
pub trait SessionStore: Send + Sync {
    async fn load(&self, key: &SessionKey) -> Result<Option<Session>, SessionError>;
    async fn save(&self, key: SessionKey, session: Session) -> Result<(), SessionError>;
}

#[derive(Default)]
pub struct InMemorySessionStore {
    sessions: tokio::sync::Mutex<HashMap<SessionKey, Session>>,
}

impl InMemorySessionStore {
    pub fn shared() -> Arc<dyn SessionStore> {
        Arc::new(Self::default())
    }
}

#[async_trait]
impl SessionStore for InMemorySessionStore {
    async fn load(&self, key: &SessionKey) -> Result<Option<Session>, SessionError> {
        let sessions = self.sessions.lock().await;
        Ok(sessions.get(key).cloned())
    }

    async fn save(&self, key: SessionKey, session: Session) -> Result<(), SessionError> {
        let mut sessions = self.sessions.lock().await;
        sessions.insert(key, session);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{InMemorySessionStore, Session, SessionKey, SessionStore};

    #[tokio::test(flavor = "current_thread")]
    async fn in_memory_store_round_trip() {
        let store = InMemorySessionStore::default();
        let key = SessionKey {
            channel: "telegram".to_string(),
            user_id: "42".to_string(),
        };
        let session = Session {
            data: json!({ "step": "approved" }),
        };

        store
            .save(key.clone(), session.clone())
            .await
            .expect("save succeeds");

        let loaded = store.load(&key).await.expect("load succeeds");
        assert_eq!(loaded, Some(session));
    }
}
