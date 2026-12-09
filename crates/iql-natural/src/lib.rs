//! IQL Natural: observation normalization and semantic interpretation boundary.
//!
//! This crate provides a deterministic, review-first baseline. It does not claim
//! to replace an LLM: production semantic understanding is supplied through the
//! `SemanticInterpreter` adapter contract.

use iql_core::{Evidence, Intent};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

/// One user or assistant turn retained in a bounded conversation context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationTurn {
    pub role: String,
    pub content: String,
}

/// Provider-neutral in-memory conversation buffer, scoped to tenant, actor and session.
/// Persistence, encryption and retention policy remain the host application's responsibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationMemory {
    tenant_id: String,
    actor_id: String,
    session_id: String,
    locale: String,
    max_turns: usize,
    max_characters: usize,
    turns: Vec<ConversationTurn>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConversationMemoryError {
    #[error("conversation scope fields must not be empty")]
    InvalidScope,
    #[error("conversation limits must be greater than zero")]
    InvalidLimits,
    #[error("turn role and content must not be empty")]
    EmptyTurn,
    #[error("a single turn exceeds the configured character budget")]
    TurnTooLarge,
}

impl ConversationMemory {
    pub fn new(
        tenant_id: impl Into<String>,
        actor_id: impl Into<String>,
        session_id: impl Into<String>,
        locale: impl Into<String>,
        max_turns: usize,
        max_characters: usize,
    ) -> Result<Self, ConversationMemoryError> {
        let tenant_id = tenant_id.into();
        let actor_id = actor_id.into();
        let session_id = session_id.into();
        let locale = locale.into();
        if tenant_id.trim().is_empty() || actor_id.trim().is_empty()
            || session_id.trim().is_empty() || locale.trim().is_empty() {
            return Err(ConversationMemoryError::InvalidScope);
        }
        if max_turns == 0 || max_characters == 0 {
            return Err(ConversationMemoryError::InvalidLimits);
        }
        Ok(Self {
            tenant_id, actor_id, session_id, locale, max_turns,
            max_characters, turns: Vec::new(),
        })
    }

    /// Add a turn, evicting oldest turns until both configured budgets are respected.
    /// Returns the number of evicted turns.
    pub fn push_turn(
        &mut self,
        role: impl Into<String>,
        content: impl Into<String>,
    ) -> Result<usize, ConversationMemoryError> {
        let role = role.into();
        let content = content.into();
        if role.trim().is_empty() || content.trim().is_empty() {
            return Err(ConversationMemoryError::EmptyTurn);
        }
        if role.chars().count() + content.chars().count() > self.max_characters {
            return Err(ConversationMemoryError::TurnTooLarge);
        }
        self.turns.push(ConversationTurn { role, content });
        let mut evicted = 0;
        while self.turns.len() > self.max_turns || self.character_count() > self.max_characters {
            self.turns.remove(0);
            evicted += 1;
        }
        Ok(evicted)
    }

    pub fn turns(&self) -> &[ConversationTurn] { &self.turns }
    pub fn tenant_id(&self) -> &str { &self.tenant_id }
    pub fn actor_id(&self) -> &str { &self.actor_id }
    pub fn session_id(&self) -> &str { &self.session_id }
    pub fn locale(&self) -> &str { &self.locale }
    pub fn character_count(&self) -> usize {
        self.turns.iter().map(|turn| turn.role.chars().count() + turn.content.chars().count()).sum()
    }
    pub fn clear(&mut self) { self.turns.clear(); }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldObservation {
    pub source: String,
    pub domain: String,
    pub description: String,
    #[serde(default)] pub facts: Value,
    #[serde(default)] pub evidence: Vec<String>,
    pub observed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntentCandidate {
    pub intent: Intent,
    pub rationale: String,
    pub evidence_refs: Vec<String>,
    pub ambiguities: Vec<String>,
    pub requires_human_review: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterpretationContext {
    pub tenant_id: String,
    pub actor_id: String,
    pub locale: String,
    pub policies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterpretationRequest {
    /// Natural-language statement supplied by a user or an event adapter.
    pub statement: String,
    /// Optional explicit domain hint, e.g. `pharmacy`, `school`, `video`.
    pub domain_hint: Option<String>,
    /// Optional target supplied by a trusted upstream system.
    pub target_hint: Option<String>,
    /// Optional stable identifier supplied by the caller.
    pub intent_id: Option<String>,
    pub priority: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticDraft {
    pub domain: String,
    pub target: String,
    pub goal: String,
    pub priority: u8,
    pub confidence: f64,
    pub rationale: String,
    pub ambiguities: Vec<String>,
}

#[derive(Debug, Error)]
pub enum SemanticError {
    #[error("semantic adapter failed: {0}")]
    Adapter(String),
    #[error("insufficient evidence: {0}")]
    InsufficientEvidence(String),
    #[error("invalid interpretation: {0}")]
    Invalid(String),
}

/// Plug in a local or hosted language model. IQL remains provider-neutral.
pub trait SemanticInterpreter: Send + Sync {
    fn interpret(
        &self,
        observation: &WorldObservation,
        context: &InterpretationContext,
    ) -> Result<Vec<IntentCandidate>, SemanticError>;
}

/// A provider adapter can implement this trait using an LLM, local model,
/// rules engine, or a hybrid pipeline. It must return structured drafts,
/// not execute actions.
pub trait NaturalLanguageProvider: Send + Sync {
    fn understand(
        &self,
        request: &InterpretationRequest,
        context: &InterpretationContext,
    ) -> Result<SemanticDraft, SemanticError>;
}

/// Convert a provider-produced semantic draft into a validated IQL Intent.
/// Evidence and tenant/actor context are attached centrally.
pub fn draft_to_candidate(
    request: &InterpretationRequest,
    context: &InterpretationContext,
    draft: SemanticDraft,
) -> Result<IntentCandidate, SemanticError> {
    if request.statement.trim().is_empty() {
        return Err(SemanticError::InsufficientEvidence("statement is empty".into()));
    }
    if draft.confidence < 0.0 || draft.confidence > 1.0 || !draft.confidence.is_finite() {
        return Err(SemanticError::Invalid("confidence must be in 0..=1".into()));
    }
    let id = request.intent_id.clone().unwrap_or_else(|| stable_intent_id(
        &context.tenant_id, &context.actor_id, &request.statement
    ));
    let intent = Intent {
        id,
        domain: draft.domain,
        target: draft.target,
        goal: draft.goal,
        priority: request.priority.unwrap_or(draft.priority).min(100),
        confidence: draft.confidence,
        context: json!({
            "tenant_id": context.tenant_id,
            "actor_id": context.actor_id,
            "locale": context.locale,
            "source_statement": request.statement,
            "policies": context.policies
        }),
        constraints: Value::Null,
        evidence: vec![Evidence {
            source: "iql-natural".into(),
            statement: request.statement.clone(),
            confidence: draft.confidence,
            metadata: json!({"rationale": draft.rationale}),
        }],
        revision: 1,
    };
    intent.validate().map_err(|e| SemanticError::Invalid(e.to_string()))?;
    let requires_human_review = draft.confidence < 0.85 || !draft.ambiguities.is_empty();
    Ok(IntentCandidate {
        intent,
        rationale: draft.rationale,
        evidence_refs: vec![],
        ambiguities: draft.ambiguities,
        requires_human_review,
    })
}

/// Deterministic baseline for explicit, structured observations. It refuses to
/// invent missing fields and always marks generated candidates for review.
pub struct StructuredFactsInterpreter;

impl SemanticInterpreter for StructuredFactsInterpreter {
    fn interpret(
        &self,
        observation: &WorldObservation,
        context: &InterpretationContext,
    ) -> Result<Vec<IntentCandidate>, SemanticError> {
        let goal = observation.facts.get("goal").and_then(Value::as_str)
            .ok_or_else(|| SemanticError::InsufficientEvidence("facts.goal is required by the deterministic adapter".into()))?;
        let target = observation.facts.get("target").and_then(Value::as_str)
            .ok_or_else(|| SemanticError::InsufficientEvidence("facts.target is required by the deterministic adapter".into()))?;
        let id = observation.facts.get("intent_id").and_then(Value::as_str)
            .ok_or_else(|| SemanticError::InsufficientEvidence("facts.intent_id is required".into()))?;
        let intent = Intent {
            id: id.into(),
            domain: observation.domain.clone(),
            target: target.into(),
            goal: goal.into(),
            priority: observation.facts.get("priority").and_then(Value::as_u64).unwrap_or(50).min(100) as u8,
            confidence: 0.5,
            context: json!({
                "tenant_id": context.tenant_id,
                "actor_id": context.actor_id,
                "source": observation.source,
                "facts": observation.facts,
                "observed_at": observation.observed_at
            }),
            constraints: Value::Null,
            evidence: observation.evidence.iter().map(|e| Evidence {
                source: observation.source.clone(),
                statement: e.clone(),
                confidence: 0.5,
                metadata: Value::Null,
            }).collect(),
            revision: 1,
        };
        intent.validate().map_err(|e| SemanticError::Invalid(e.to_string()))?;
        Ok(vec![IntentCandidate {
            intent,
            rationale: "Created from explicit structured facts; confidence is provisional".into(),
            evidence_refs: observation.evidence.clone(),
            ambiguities: vec!["Natural-language provider is not configured".into()],
            requires_human_review: true,
        }])
    }
}

/// Small rule-based interpreter for explicit French and English goal statements.
/// It is intentionally conservative and intended for demos/offline fallback,
/// not as a substitute for a production semantic model.
pub struct RuleBasedNaturalInterpreter;

impl NaturalLanguageProvider for RuleBasedNaturalInterpreter {
    fn understand(
        &self,
        request: &InterpretationRequest,
        _context: &InterpretationContext,
    ) -> Result<SemanticDraft, SemanticError> {
        let statement = request.statement.trim();
        if statement.is_empty() {
            return Err(SemanticError::InsufficientEvidence("statement is empty".into()));
        }
        let lower = statement.to_lowercase();
        let goal = normalize_goal(statement);
        let domain = request.domain_hint.clone().unwrap_or_else(|| infer_domain(&lower));
        let target = request.target_hint.clone().unwrap_or_else(|| infer_target(&lower, &domain));
        let mut ambiguities = Vec::new();
        if target == "unspecified" {
            ambiguities.push("Target entity could not be identified".into());
        }
        if domain == "general" && request.domain_hint.is_none() {
            ambiguities.push("Domain could not be identified; provide a domain hint".into());
        }
        let priority = request.priority.unwrap_or_else(|| infer_priority(&lower)).min(100);
        let confidence = if ambiguities.is_empty() { 0.72 } else { 0.42 };
        Ok(SemanticDraft {
            domain, target, goal, priority, confidence,
            rationale: "Rule-based extraction of an explicit goal; verify entities and context".into(),
            ambiguities,
        })
    }
}

fn normalize_goal(s: &str) -> String {
    let mut out = s.trim().trim_end_matches(|c: char| matches!(c, '.' | '!' | '?')).to_string();
    let lower = out.to_lowercase();
    for prefix in [
        "je veux que ", "je veux ", "nous voulons ", "il faut ", "merci de ",
        "please ", "i want you to ", "i want to ", "we need to ", "we want to ",
        "could you ", "can you "
    ] {
        if lower.starts_with(prefix) {
            out = out[prefix.len()..].trim().to_string();
            break;
        }
    }
    if out.is_empty() { s.trim().to_string() } else { out }
}

fn infer_domain(s: &str) -> String {
    for (domain, words) in [
        ("pharmacy", &["pharmacie", "médicament", "medicament", "stock", "vente", "pharmacy", "medicine"][..]),
        ("school", &["école", "ecole", "élève", "eleve", "étudiant", "etudiant", "formation", "school", "student"][..]),
        ("video", &["vidéo", "video", "montage", "avatar", "render"][..]),
        ("finance", &["comptabilité", "comptabilite", "facture", "paiement", "budget", "finance"][..]),
        ("software", &["application", "logiciel", "code", "bug", "api", "software"][..]),
    ] {
        if words.iter().any(|w| s.contains(w)) { return domain.into(); }
    }
    "general".into()
}

fn infer_target(s: &str, domain: &str) -> String {
    let pairs: &[(&str, &str)] = match domain {
        "pharmacy" => &[("stock", "stock"), ("médicament", "medicine"), ("medicament", "medicine"), ("vente", "sales"), ("fournisseur", "supplier")],
        "school" => &[("élève", "learner"), ("eleve", "learner"), ("étudiant", "student"), ("etudiant", "student"), ("cours", "course"), ("formation", "training")],
        "video" => &[("vidéo", "video"), ("video", "video"), ("avatar", "avatar"), ("montage", "project")],
        "finance" => &[("facture", "invoice"), ("paiement", "payment"), ("budget", "budget"), ("comptabilité", "ledger"), ("comptabilite", "ledger")],
        "software" => &[("application", "application"), ("logiciel", "software"), ("api", "api"), ("bug", "defect")],
        _ => &[],
    };
    for (needle, target) in pairs {
        if s.contains(needle) { return (*target).into(); }
    }
    "unspecified".into()
}

fn infer_priority(s: &str) -> u8 {
    if ["urgent", "immédiatement", "immediatement", "critical", "critique", "asap"].iter().any(|w| s.contains(w)) { 90 }
    else if ["important", "rapidement", "soon"].iter().any(|w| s.contains(w)) { 75 }
    else { 50 }
}

fn stable_intent_id(tenant: &str, actor: &str, statement: &str) -> String {
    // Stable non-cryptographic identifier; callers needing global uniqueness
    // should provide an ID from their identity service.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{tenant}\0{actor}\0{statement}").as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("intent-{h:016x}")
}


/// A normalized semantic frame extracted before an intent is persisted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticFrame {
    pub language: String,
    pub domain: String,
    pub action: String,
    pub target: String,
    pub entities: Vec<EntityMention>,
    pub negated: bool,
    pub urgency: String,
    pub missing_slots: Vec<String>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntityMention {
    pub entity_type: String,
    pub value: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum IntentSignal {
    Create,
    Analyze,
    Monitor,
    Improve,
    Replenish,
    Teach,
    Generate,
    Unknown,
}

/// Conservative multilingual semantic extraction. It is deterministic and
/// explainable: it identifies a small supported vocabulary and marks gaps
/// instead of pretending to understand arbitrary language.
pub fn extract_semantic_frame(statement: &str, domain_hint: Option<&str>) -> Result<SemanticFrame, SemanticError> {
    let raw = statement.trim();
    if raw.is_empty() {
        return Err(SemanticError::InsufficientEvidence("statement is empty".into()));
    }
    let lower = raw.to_lowercase();
    let language = if [" je ", "nous ", " veuillez ", " stock ", "élève", "ecole", "école"]
        .iter().any(|w| lower.contains(w)) { "fr" } else { "en" }.to_string();

    let domain = domain_hint.map(str::to_string).unwrap_or_else(|| infer_domain(&lower));
    let action = if ["réapprovision", "reapprovision", "replenish", "restock", "commander"].iter().any(|w| lower.contains(w)) {
        "replenish"
    } else if ["analyse", "analyser", "analyze", "analyse", "examiner", "review"].iter().any(|w| lower.contains(w)) {
        "analyze"
    } else if ["surveille", "surveiller", "monitor", "watch", "détecte", "detect"].iter().any(|w| lower.contains(w)) {
        "monitor"
    } else if ["améliore", "ameliorer", "improve", "optimise", "optimize"].iter().any(|w| lower.contains(w)) {
        "improve"
    } else if ["enseigne", "former", "teach", "train", "apprendre"].iter().any(|w| lower.contains(w)) {
        "teach"
    } else if ["crée", "creer", "create", "génère", "generer", "generate", "produis"].iter().any(|w| lower.contains(w)) {
        "create"
    } else { "unknown" }.to_string();

    let target = request_target(&lower, &domain);
    let negated = ["ne pas", "n' pas", "never", "do not", "don't", "sans ", "interdit"].iter().any(|w| lower.contains(w));
    let urgency = if ["urgent", "immédiatement", "immediatement", "critical", "critique", "asap"].iter().any(|w| lower.contains(w)) {
        "critical"
    } else if ["rapidement", "soon", "important"].iter().any(|w| lower.contains(w)) { "high" } else { "normal" }.to_string();

    let mut entities = Vec::new();
    let mut missing_slots = Vec::new();
    if domain == "general" { missing_slots.push("domain".into()); }
    if target == "unspecified" { missing_slots.push("target".into()); }
    if action == "unknown" { missing_slots.push("action".into()); }
    if negated { missing_slots.push("policy_interpretation".into()); }

    // Entity extraction is intentionally limited to domain vocabulary.
    for (needle, kind, value) in [
        ("médicament", "resource", "medicine"),
        ("medicament", "resource", "medicine"),
        ("stock", "resource", "stock"),
        ("fournisseur", "organization", "supplier"),
        ("élève", "person", "learner"),
        ("eleve", "person", "learner"),
        ("étudiant", "person", "student"),
        ("etudiant", "person", "student"),
        ("formation", "program", "training"),
        ("facture", "document", "invoice"),
        ("paiement", "transaction", "payment"),
        ("vidéo", "media", "video"),
        ("video", "media", "video"),
        ("avatar", "media", "avatar"),
    ] {
        if let Some(byte_pos) = lower.find(needle) {
            entities.push(EntityMention {
                entity_type: kind.into(), value: value.into(),
                start: byte_pos, end: byte_pos + needle.len()
            });
        }
    }
    entities.sort_by_key(|e| e.start);
    entities.dedup_by(|a,b| a.start == b.start && a.value == b.value);

    let mut confidence: f64 = 0.45;
    if domain != "general" { confidence += 0.15; }
    if target != "unspecified" { confidence += 0.15; }
    if action != "unknown" { confidence += 0.15; }
    if !entities.is_empty() { confidence += 0.05; }
    if negated { confidence -= 0.15; }
    confidence = confidence.clamp(0.0, 0.95);

    Ok(SemanticFrame { language, domain, action, target, entities, negated, urgency, missing_slots, confidence })
}

fn request_target(lower: &str, domain: &str) -> String {
    let inferred = infer_target(lower, domain);
    if inferred != "unspecified" { return inferred; }
    // A few action-specific targets which are unambiguous in supported phrases.
    if ["ventes", "sales", "chiffre d'affaires", "revenue"].iter().any(|w| lower.contains(w)) { return "sales".into(); }
    if ["notes", "grades", "résultats", "results"].iter().any(|w| lower.contains(w)) { return "grades".into(); }
    if ["clients", "customers"].iter().any(|w| lower.contains(w)) { return "customers".into(); }
    "unspecified".into()
}

/// Build a reviewable candidate from a semantic frame. A missing action, target,
/// or domain is not silently filled with a guess.
pub fn interpret_to_candidate(
    request: &InterpretationRequest,
    context: &InterpretationContext,
) -> Result<IntentCandidate, SemanticError> {
    let frame = extract_semantic_frame(&request.statement, request.domain_hint.as_deref())?;
    if frame.action == "unknown" {
        return Err(SemanticError::InsufficientEvidence("could not identify an action; clarify what should be done".into()));
    }
    if frame.target == "unspecified" {
        return Err(SemanticError::InsufficientEvidence("could not identify a target; clarify what the action concerns".into()));
    }
    let goal = format!("{} {}", frame.action, frame.target);
    let draft = SemanticDraft {
        domain: frame.domain.clone(),
        target: frame.target.clone(),
        goal,
        priority: request.priority.unwrap_or_else(|| if frame.urgency == "critical" { 95 } else if frame.urgency == "high" { 75 } else { 50 }),
        confidence: frame.confidence,
        rationale: format!("{}-language semantic frame; action={}, urgency={}", frame.language, frame.action, frame.urgency),
        ambiguities: frame.missing_slots.clone(),
    };
    let mut candidate = draft_to_candidate(request, context, draft)?;
    // The rule-based frame extractor uses uncalibrated heuristics (see IQL_NATURAL_SEMANTIC_PIPELINE.md):
    // a high score must never bypass human review of a natural-language interpretation.
    candidate.requires_human_review = true;
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> InterpretationContext {
        InterpretationContext { tenant_id:"tenant-a".into(), actor_id:"user-1".into(), locale:"fr-FR".into(), policies:vec![] }
    }

    #[test]
    fn structured_facts_become_reviewable_intent() {
        let obs=WorldObservation {
            source:"inventory-monitor".into(), domain:"pharmacy".into(),
            description:"Reorder threshold reached".into(),
            facts:json!({"intent_id":"intent-42","target":"medicine-stock","goal":"prepare replenishment","priority":90}),
            evidence:vec!["stock-event-7".into()], observed_at:None
        };
        let candidates=StructuredFactsInterpreter.interpret(&obs,&ctx()).unwrap();
        assert_eq!(candidates.len(),1);
        assert!(candidates[0].requires_human_review);
        assert_eq!(candidates[0].intent.priority,90);
    }

    #[test]
    fn missing_structured_goal_is_not_guessed() {
        let obs=WorldObservation { source:"sensor".into(),domain:"iot".into(),description:"something happened".into(),facts:json!({}),evidence:vec![],observed_at:None };
        assert!(StructuredFactsInterpreter.interpret(&obs,&ctx()).is_err());
    }

    #[test]
    fn french_statement_becomes_reviewable_candidate() {
        let request = InterpretationRequest {
            statement:"Je veux réapprovisionner le stock de médicaments, c'est urgent.".into(),
            domain_hint:None, target_hint:None, intent_id:None, priority:None
        };
        let draft = RuleBasedNaturalInterpreter.understand(&request, &ctx()).unwrap();
        assert_eq!(draft.domain, "pharmacy");
        assert_eq!(draft.target, "stock");
        assert_eq!(draft.priority, 90);
        assert!(draft.confidence < 0.85);
    }

    #[test]
    fn explicit_hints_override_heuristics() {
        let request = InterpretationRequest {
            statement:"Prepare the next release".into(),
            domain_hint:Some("software".into()), target_hint:Some("release".into()),
            intent_id:Some("release-1".into()), priority:Some(88)
        };
        let draft = RuleBasedNaturalInterpreter.understand(&request, &ctx()).unwrap();
        assert_eq!(draft.domain, "software");
        assert_eq!(draft.target, "release");
        assert_eq!(draft.priority, 88);
        assert!(draft.ambiguities.is_empty());
    }

    #[test]
    fn draft_is_validated_and_requires_review() {
        let req = InterpretationRequest { statement:"Je veux gérer les factures".into(), domain_hint:None, target_hint:None, intent_id:None, priority:None };
        let draft = RuleBasedNaturalInterpreter.understand(&req, &ctx()).unwrap();
        let candidate = draft_to_candidate(&req, &ctx(), draft).unwrap();
        assert!(candidate.requires_human_review);
        assert_eq!(candidate.intent.domain, "finance");
        assert!(candidate.intent.validate().is_ok());
    }

    #[test]
    fn empty_statement_is_rejected() {
        let req = InterpretationRequest { statement:"  ".into(), domain_hint:None, target_hint:None, intent_id:None, priority:None };
        assert!(RuleBasedNaturalInterpreter.understand(&req, &ctx()).is_err());
    }

    #[test]
    fn semantic_frame_extracts_french_pharmacy_request() {
        let frame = extract_semantic_frame(
            "Je veux réapprovisionner le stock de médicaments, c'est urgent.", None
        ).unwrap();
        assert_eq!(frame.domain, "pharmacy");
        assert_eq!(frame.action, "replenish");
        assert_eq!(frame.target, "stock");
        assert_eq!(frame.urgency, "critical");
        assert!(!frame.entities.is_empty());
    }

    #[test]
    fn semantic_interpretation_refuses_missing_action() {
        let req = InterpretationRequest {
            statement: "Le stock de médicaments".into(),
            domain_hint: None, target_hint: None, intent_id: None, priority: None
        };
        assert!(interpret_to_candidate(&req, &ctx()).is_err());
    }

    #[test]
    fn semantic_interpretation_builds_candidate() {
        let req = InterpretationRequest {
            statement: "Analyse les ventes de la pharmacie".into(),
            domain_hint: None, target_hint: None, intent_id: Some("sales-analysis".into()), priority: None
        };
        let candidate = interpret_to_candidate(&req, &ctx()).unwrap();
        assert_eq!(candidate.intent.id, "sales-analysis");
        assert_eq!(candidate.intent.domain, "pharmacy");
        assert_eq!(candidate.intent.target, "sales");
        assert!(candidate.requires_human_review);
    }
    #[test]
    fn conversation_memory_evicts_oldest_turns_to_stay_bounded() {
        let mut memory = ConversationMemory::new("tenant-a", "user-1", "session-1", "fr-FR", 2, 64).unwrap();
        assert_eq!(memory.push_turn("user", "Bonjour").unwrap(), 0);
        assert_eq!(memory.push_turn("assistant", "Bonjour !").unwrap(), 0);
        assert_eq!(memory.push_turn("user", "Je veux gérer le stock").unwrap(), 1);
        assert_eq!(memory.turns().len(), 2);
        assert_eq!(memory.turns()[0].role, "assistant");
        assert!(memory.character_count() <= 64);
        assert_eq!(memory.session_id(), "session-1");
    }

    #[test]
    fn conversation_memory_rejects_oversized_turn_without_mutating_buffer() {
        let mut memory = ConversationMemory::new("tenant-a", "user-1", "session-1", "fr-FR", 3, 8).unwrap();
        assert_eq!(memory.push_turn("user", "ce message est trop long"), Err(ConversationMemoryError::TurnTooLarge));
        assert!(memory.turns().is_empty());
    }

    #[test]
    fn conversation_memory_requires_explicit_scope_and_limits() {
        assert!(matches!(
            ConversationMemory::new("", "actor", "session", "fr-FR", 4, 100),
            Err(ConversationMemoryError::InvalidScope)
        ));
        assert!(matches!(
            ConversationMemory::new("tenant", "actor", "session", "fr-FR", 0, 100),
            Err(ConversationMemoryError::InvalidLimits)
        ));
    }

}
