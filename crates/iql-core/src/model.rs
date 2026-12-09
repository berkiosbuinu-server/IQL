use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub source: String,
    pub statement: String,
    pub confidence: f64,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Intent {
    pub id: String,
    pub domain: String,
    pub target: String,
    pub goal: String,
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub context: Value,
    #[serde(default)]
    pub constraints: Value,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default = "default_revision")]
    pub revision: u64,
}
fn default_priority() -> u8 { 50 }
fn default_confidence() -> f64 { 1.0 }
fn default_revision() -> u64 { 1 }

#[derive(Debug, Error)]
pub enum IntentValidationError {
    #[error("{0} must not be empty")]
    Empty(&'static str),
    #[error("priority must be in 0..=100")]
    Priority,
    #[error("confidence must be finite and in 0..=1")]
    Confidence,
    #[error("revision must be >= 1")]
    Revision,
}
impl Intent {
    pub fn validate(&self) -> Result<(), IntentValidationError> {
        for (name, value) in [("id", &self.id), ("domain", &self.domain), ("target", &self.target), ("goal", &self.goal)] {
            if value.trim().is_empty() { return Err(IntentValidationError::Empty(name)); }
        }
        if self.priority > 100 { return Err(IntentValidationError::Priority); }
        if !self.confidence.is_finite() || !(0.0..=1.0).contains(&self.confidence) { return Err(IntentValidationError::Confidence); }
        if self.revision == 0 { return Err(IntentValidationError::Revision); }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RelationType { DependsOn, ConflictsWith, ParentOf, ChildOf, Causes, Supports, Opposes, RelatedTo, DerivedFrom }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IntentRelation {
    pub source_id: String,
    pub relation_type: RelationType,
    pub target_id: String,
    pub weight: f64,
    #[serde(default)]
    pub metadata: Value,
}
