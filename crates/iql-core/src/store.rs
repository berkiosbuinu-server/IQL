use crate::{Intent, IntentRelation};
use idb_core::{Database, IndexEntry, QueryPlan};
use thiserror::Error;
use std::{path::Path, sync::Mutex};

#[derive(Debug, Error)]
pub enum IqlStoreError {
    #[error("IDB error: {0}")]
    Storage(#[from] idb_core::StoreError),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("intent validation error: {0}")]
    Validation(String),
    #[error("query error: {0}")]
    Query(#[from] idb_core::QueryError),
}
/// Thread-safe facade; IDB v0.6 remains a serialized single-writer engine.
pub struct IqlDatabase { inner: Mutex<Database> }
impl IqlDatabase {
    /// Open a native IDB database file (for example `ecole_db.idb`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, IqlStoreError> { Ok(Self { inner: Mutex::new(Database::open_idb(path)?) }) }
    pub fn put_intent(&self, intent: &Intent) -> Result<(), IqlStoreError> {
        intent.validate().map_err(|e| IqlStoreError::Validation(e.to_string()))?;
        let payload = serde_json::to_vec(intent)?;
        let indexes = [IndexEntry::new("kind", "intent"), IndexEntry::new("domain", &intent.domain), IndexEntry::new("target", &intent.target), IndexEntry::new("priority", format!("{:03}", intent.priority))];
        self.inner.lock().expect("IDB mutex poisoned").put_indexed(intent.id.clone(), payload, &indexes)?;
        Ok(())
    }

    /// Atomically persist a group of intents in one IDB WAL transaction.
    pub fn put_intents_atomic(&self, intents: &[Intent]) -> Result<usize, IqlStoreError> {
        let mut guard = self.inner.lock().expect("IDB mutex poisoned");
        let mut tx = guard.transaction();
        for intent in intents {
            intent.validate().map_err(|e| IqlStoreError::Validation(e.to_string()))?;
            let payload = serde_json::to_vec(intent)?;
            let indexes = [
                IndexEntry::new("kind", "intent"),
                IndexEntry::new("domain", &intent.domain),
                IndexEntry::new("target", &intent.target),
                IndexEntry::new("priority", format!("{:03}", intent.priority)),
            ];
            tx.put_indexed(intent.id.clone(), payload, &indexes)?;
        }
        Ok(tx.commit()?)
    }

    /// Persist a typed intent relation as a separately indexed native record.
    pub fn put_relation(&self, relation: &IntentRelation) -> Result<(), IqlStoreError> {
        if relation.source_id.trim().is_empty() || relation.target_id.trim().is_empty() {
            return Err(IqlStoreError::Validation("relation endpoints must not be empty".into()));
        }
        if !relation.weight.is_finite() || !(0.0..=1.0).contains(&relation.weight) {
            return Err(IqlStoreError::Validation("relation weight must be finite and in 0..=1".into()));
        }
        let id = format!("relation:{}:{:?}:{}", relation.source_id, relation.relation_type, relation.target_id);
        let payload = serde_json::to_vec(relation)?;
        let indexes = [
            IndexEntry::new("kind", "intent_relation"),
            IndexEntry::new("source_id", &relation.source_id),
            IndexEntry::new("target_id", &relation.target_id),
            IndexEntry::new("relation_type", format!("{:?}", relation.relation_type)),
        ];
        self.inner.lock().expect("IDB mutex poisoned").put_indexed(id, payload, &indexes)?;
        Ok(())
    }

    /// Load outgoing relations for an intent, ordered by their stable document IDs.
    pub fn relations_from(&self, source_id: &str) -> Result<Vec<IntentRelation>, IqlStoreError> {
        let guard = self.inner.lock().expect("IDB mutex poisoned");
        let mut result = Vec::new();
        for id in guard.find_by_index("source_id", source_id) {
            if let Some(doc) = guard.try_get(&id)? {
                if let Ok(relation) = serde_json::from_slice::<IntentRelation>(&doc.payload) {
                    result.push(relation);
                }
            }
        }
        Ok(result)
    }

    pub fn get_intent(&self, id: &str) -> Result<Option<Intent>, IqlStoreError> {
        let guard = self.inner.lock().expect("IDB mutex poisoned");
        match guard.try_get(id)? { Some(doc) => Ok(Some(serde_json::from_slice(&doc.payload)?)), None => Ok(None) }
    }

    /// Execute a compiled IQL query and decode matching intent documents.
    /// Returns the native IDB execution plan for observability.
    pub fn query_intents(
        &self,
        query: &crate::IqlQuery,
    ) -> Result<(Vec<Intent>, QueryPlan), IqlStoreError> {
        let native = query.to_idb_query().map_err(|e| IqlStoreError::Validation(e.to_string()))?;
        let guard = self.inner.lock().expect("IDB mutex poisoned");
        let result = guard.query(&native)?;
        let mut intents = Vec::with_capacity(result.documents.len());
        for document in result.documents {
            // The `kind` index is used by all IQL intent records. Ignore other
            // IDB record types (for example, separately stored relationships).
            if let Ok(intent) = serde_json::from_slice::<Intent>(&document.payload) {
                intents.push(intent);
            }
        }
        Ok((intents, result.plan))
    }

    /// Explain the native IDB plan without returning document payloads.
    pub fn explain_intents(
        &self,
        query: &crate::IqlQuery,
    ) -> Result<QueryPlan, IqlStoreError> {
        let native = query.to_idb_query().map_err(|e| IqlStoreError::Validation(e.to_string()))?;
        let guard = self.inner.lock().expect("IDB mutex poisoned");
        Ok(guard.explain_query(&native)?)
    }
}
