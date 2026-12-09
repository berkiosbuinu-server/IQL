//! IQL Autonomous: persistent-goal orchestration and policy-gated action lifecycle.
use iql_core::Intent;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum GoalStatus { Proposed, Active, Blocked, Completed, Cancelled }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistentGoal { pub id:String, pub intent_id:String, pub status:GoalStatus, pub owner:String, pub next_review_at:Option<String> }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep { pub id:String, pub description:String, pub depends_on:Vec<String>, pub action_id:Option<String>, pub required_permissions:Vec<String> }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionPlan { pub id:String, pub goal_id:String, pub steps:Vec<PlanStep>, pub approved:bool }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldEvent { pub id:String, pub event_type:String, pub domain:String, pub facts:serde_json::Value, pub occurred_at:String }
#[derive(Debug, Error)]
pub enum AutonomousError { #[error("goal intent does not match") ] IntentMismatch, #[error("plan has no steps")] EmptyPlan, #[error("unknown dependency {0}")] UnknownDependency(String), #[error("plan contains a dependency cycle")] DependencyCycle,
#[error("duplicate plan step id {0}")] DuplicateStep(String),
#[error("execution requires explicit approval")] ApprovalRequired,
#[error("missing permission {0}")] PermissionDenied(String) }
/// Produces a validated, non-executing plan. External actions remain host adapters.
pub struct AutonomousCoordinator;
impl AutonomousCoordinator {
    pub fn validate_goal(goal:&PersistentGoal, intent:&Intent)->Result<(),AutonomousError>{ if goal.intent_id != intent.id {Err(AutonomousError::IntentMismatch)} else {Ok(())} }
    pub fn validate_plan(plan:&ExecutionPlan)->Result<(),AutonomousError>{
        if plan.steps.is_empty(){return Err(AutonomousError::EmptyPlan)}
        let mut ids=std::collections::BTreeSet::new();
        for step in &plan.steps {
            if !ids.insert(step.id.as_str()) { return Err(AutonomousError::DuplicateStep(step.id.clone())); }
        }
        for step in &plan.steps {
            for dep in &step.depends_on {
                if !ids.contains(dep.as_str()){return Err(AutonomousError::UnknownDependency(dep.clone()))}
            }
        }
        Self::topological_order(plan).map(|_|())
    }
    /// Return a deterministic dependency-safe execution order. No action is run.
    pub fn topological_order(plan:&ExecutionPlan)->Result<Vec<String>,AutonomousError>{
        let mut indegree:std::collections::BTreeMap<String,usize>=std::collections::BTreeMap::new();
        let mut outgoing:std::collections::BTreeMap<String,Vec<String>>=std::collections::BTreeMap::new();
        for step in &plan.steps {
            if indegree.insert(step.id.clone(),step.depends_on.len()).is_some() {
                return Err(AutonomousError::DuplicateStep(step.id.clone()));
            }
            for dep in &step.depends_on {
                outgoing.entry(dep.clone()).or_default().push(step.id.clone());
            }
        }
        for step in &plan.steps {
            for dep in &step.depends_on {
                if !indegree.contains_key(dep) { return Err(AutonomousError::UnknownDependency(dep.clone())); }
            }
        }
        let mut ready:std::collections::BTreeSet<String>=indegree.iter()
            .filter(|(_,degree)| **degree==0).map(|(id,_)|id.clone()).collect();
        let mut order=Vec::with_capacity(plan.steps.len());
        while let Some(id)=ready.iter().next().cloned() {
            ready.remove(&id);
            order.push(id.clone());
            if let Some(children)=outgoing.get(&id) {
                for child in children {
                    if let Some(degree)=indegree.get_mut(child) {
                        *degree-=1;
                        if *degree==0 { ready.insert(child.clone()); }
                    }
                }
            }
        }
        if order.len()!=plan.steps.len() { return Err(AutonomousError::DependencyCycle); }
        Ok(order)
    }
    pub fn authorize_execution(plan:&ExecutionPlan)->Result<(),AutonomousError>{
        Self::validate_plan(plan)?;
        if !plan.approved {return Err(AutonomousError::ApprovalRequired)}
        Ok(())
    }
    /// Authorization requires explicit approval and every permission requested
    /// by every step to be present in the caller's granted permission set.
    pub fn authorize_execution_with_permissions(
        plan:&ExecutionPlan, granted:&std::collections::BTreeSet<String>
    )->Result<(),AutonomousError>{
        Self::authorize_execution(plan)?;
        for step in &plan.steps {
            for permission in &step.required_permissions {
                if !granted.contains(permission) {
                    return Err(AutonomousError::PermissionDenied(permission.clone()));
                }
            }
        }
        Ok(())
    }
}


/// Declarative event rule. Fact values are compared exactly; richer predicates
/// will be supplied by the IQL Core expression engine in a later milestone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRule {
    pub id: String,
    pub domain: String,
    pub event_type: String,
    #[serde(default)]
    pub required_facts: std::collections::BTreeMap<String, serde_json::Value>,
}

pub struct EventMatcher;
impl EventMatcher {
    pub fn matches(rule:&EventRule, event:&WorldEvent)->bool {
        if rule.domain != event.domain || rule.event_type != event.event_type { return false; }
        rule.required_facts.iter().all(|(key,expected)| event.facts.get(key)==Some(expected))
    }
}

#[cfg(test)]
mod extended_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn step(id:&str, deps:Vec<&str>)->PlanStep {
        PlanStep { id:id.into(), description:id.into(), depends_on:deps.into_iter().map(str::to_string).collect(), action_id:None, required_permissions:vec![] }
    }

    #[test]
    fn topological_order_respects_dependencies() {
        let plan=ExecutionPlan { id:"p".into(), goal_id:"g".into(), approved:false,
            steps:vec![step("publish",vec!["build"]),step("build",vec![]),step("test",vec!["build"])] };
        let order=AutonomousCoordinator::topological_order(&plan).unwrap();
        let build=order.iter().position(|x|x=="build").unwrap();
        assert!(build < order.iter().position(|x|x=="publish").unwrap());
        assert!(build < order.iter().position(|x|x=="test").unwrap());
    }

    #[test]
    fn dependency_cycle_is_rejected() {
        let plan=ExecutionPlan { id:"p".into(), goal_id:"g".into(), approved:true,
            steps:vec![step("a",vec!["b"]),step("b",vec!["a"])] };
        assert!(matches!(AutonomousCoordinator::validate_plan(&plan),Err(AutonomousError::DependencyCycle)));
    }

    #[test]
    fn execution_checks_granted_permissions() {
        let mut s=step("send",vec![]);
        s.required_permissions=vec!["email.send".into()];
        let plan=ExecutionPlan { id:"p".into(), goal_id:"g".into(), approved:true, steps:vec![s] };
        assert!(matches!(AutonomousCoordinator::authorize_execution_with_permissions(&plan,&BTreeSet::new()),
            Err(AutonomousError::PermissionDenied(_))));
        let granted=BTreeSet::from(["email.send".to_string()]);
        assert!(AutonomousCoordinator::authorize_execution_with_permissions(&plan,&granted).is_ok());
    }

    #[test]
    fn event_rule_matches_domain_type_and_facts() {
        let rule=EventRule { id:"low-stock".into(), domain:"pharmacy".into(), event_type:"stock.threshold".into(),
            required_facts:std::collections::BTreeMap::from([("quantity".into(),serde_json::json!(2))]) };
        let event=WorldEvent { id:"e1".into(), event_type:"stock.threshold".into(), domain:"pharmacy".into(),
            facts:serde_json::json!({"quantity":2,"product":"A"}), occurred_at:"2026-12-07T00:00:00Z".into() };
        assert!(EventMatcher::matches(&rule,&event));
    }
}

/// Durable repository for autonomous goals, plans and observed world events.
/// The repository stores typed JSON records in IDB and maintains native
/// secondary indexes for status, goal association, domain and event type.
pub mod persistence {
    use super::{EventRule, ExecutionPlan, GoalStatus, PersistentGoal, WorldEvent};
    use idb_core::{Database, IndexEntry};
    use std::path::Path;
    use std::sync::Mutex;
    use thiserror::Error;

    #[derive(Debug, Error)]
    pub enum AutonomousStoreError {
        #[error("IDB storage error: {0}")]
        Storage(#[from] idb_core::StoreError),
        #[error("record serialization error: {0}")]
        Serialization(#[from] serde_json::Error),
        #[error("invalid autonomous record: {0}")]
        Invalid(String),
    }

    /// Thread-safe facade over IDB's single-writer database handle.
    pub struct AutonomousStore {
        database: Mutex<Database>,
    }

    impl AutonomousStore {
        pub fn open(path: impl AsRef<Path>) -> Result<Self, AutonomousStoreError> {
            Ok(Self { database: Mutex::new(Database::open(path)?) })
        }

        pub fn save_goal(&self, goal: &PersistentGoal) -> Result<(), AutonomousStoreError> {
            require_id("goal id", &goal.id)?;
            require_id("intent id", &goal.intent_id)?;
            require_id("owner", &goal.owner)?;
            let payload = serde_json::to_vec(goal)?;
            let indexes = [
                IndexEntry::new("autonomous_kind", "goal"),
                IndexEntry::new("goal_status", format!("{:?}", goal.status)),
                IndexEntry::new("goal_intent", &goal.intent_id),
                IndexEntry::new("goal_owner", &goal.owner),
            ];
            self.database.lock().expect("IDB mutex poisoned")
                .put_indexed(goal_key(&goal.id), payload, &indexes)?;
            Ok(())
        }

        pub fn get_goal(&self, id: &str) -> Result<Option<PersistentGoal>, AutonomousStoreError> {
            require_id("goal id", id)?;
            let db = self.database.lock().expect("IDB mutex poisoned");
            match db.try_get(&goal_key(id))? {
                Some(document) => Ok(Some(serde_json::from_slice(&document.payload)?)),
                None => Ok(None),
            }
        }

        pub fn goals_by_status(
            &self,
            status: GoalStatus,
        ) -> Result<Vec<PersistentGoal>, AutonomousStoreError> {
            let db = self.database.lock().expect("IDB mutex poisoned");
            let mut goals = Vec::new();
            for id in db.find_by_index("goal_status", &format!("{:?}", status)) {
                if let Some(document) = db.try_get(&id)? {
                    if let Ok(goal) = serde_json::from_slice::<PersistentGoal>(&document.payload) {
                        goals.push(goal);
                    }
                }
            }
            goals.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(goals)
        }

        pub fn save_plan(&self, plan: &ExecutionPlan) -> Result<(), AutonomousStoreError> {
            require_id("plan id", &plan.id)?;
            require_id("plan goal id", &plan.goal_id)?;
            let payload = serde_json::to_vec(plan)?;
            let indexes = [
                IndexEntry::new("autonomous_kind", "plan"),
                IndexEntry::new("plan_goal", &plan.goal_id),
            ];
            self.database.lock().expect("IDB mutex poisoned")
                .put_indexed(plan_key(&plan.id), payload, &indexes)?;
            Ok(())
        }

        pub fn get_plan(&self, id: &str) -> Result<Option<ExecutionPlan>, AutonomousStoreError> {
            require_id("plan id", id)?;
            let db = self.database.lock().expect("IDB mutex poisoned");
            match db.try_get(&plan_key(id))? {
                Some(document) => Ok(Some(serde_json::from_slice(&document.payload)?)),
                None => Ok(None),
            }
        }

        pub fn save_event_rule(&self, rule: &EventRule) -> Result<(), AutonomousStoreError> {
            require_id("event rule id", &rule.id)?;
            require_id("event rule domain", &rule.domain)?;
            require_id("event rule type", &rule.event_type)?;
            let payload = serde_json::to_vec(rule)?;
            let indexes = [
                IndexEntry::new("autonomous_kind", "event_rule"),
                IndexEntry::new("rule_domain", &rule.domain),
                IndexEntry::new("rule_event_type", &rule.event_type),
            ];
            self.database.lock().expect("IDB mutex poisoned")
                .put_indexed(rule_key(&rule.id), payload, &indexes)?;
            Ok(())
        }

        pub fn event_rules_by_domain(
            &self,
            domain: &str,
        ) -> Result<Vec<EventRule>, AutonomousStoreError> {
            require_id("event rule domain", domain)?;
            let db = self.database.lock().expect("IDB mutex poisoned");
            let mut rules = Vec::new();
            for id in db.find_by_index("rule_domain", domain) {
                if let Some(document) = db.try_get(&id)? {
                    if let Ok(rule) = serde_json::from_slice::<EventRule>(&document.payload) {
                        rules.push(rule);
                    }
                }
            }
            rules.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(rules)
        }

        /// Return the IDs of persisted rules that match this event.
        /// This evaluates declarative predicates only; it does not execute actions.
        pub fn matching_event_rules(
            &self,
            event: &WorldEvent,
        ) -> Result<Vec<String>, AutonomousStoreError> {
            let rules = self.event_rules_by_domain(&event.domain)?;
            Ok(rules.into_iter()
                .filter(|rule| super::EventMatcher::matches(rule, event))
                .map(|rule| rule.id)
                .collect())
        }

        pub fn append_event(&self, event: &WorldEvent) -> Result<(), AutonomousStoreError> {
            require_id("event id", &event.id)?;
            require_id("event type", &event.event_type)?;
            require_id("event domain", &event.domain)?;
            require_id("event timestamp", &event.occurred_at)?;
            let payload = serde_json::to_vec(event)?;
            let indexes = [
                IndexEntry::new("autonomous_kind", "event"),
                IndexEntry::new("event_type", &event.event_type),
                IndexEntry::new("event_domain", &event.domain),
            ];
            self.database.lock().expect("IDB mutex poisoned")
                .put_indexed(event_key(&event.id), payload, &indexes)?;
            Ok(())
        }

        pub fn events_by_type(
            &self,
            event_type: &str,
        ) -> Result<Vec<WorldEvent>, AutonomousStoreError> {
            require_id("event type", event_type)?;
            let db = self.database.lock().expect("IDB mutex poisoned");
            let mut events = Vec::new();
            for id in db.find_by_index("event_type", event_type) {
                if let Some(document) = db.try_get(&id)? {
                    if let Ok(event) = serde_json::from_slice::<WorldEvent>(&document.payload) {
                        events.push(event);
                    }
                }
            }
            events.sort_by(|a, b| a.occurred_at.cmp(&b.occurred_at).then_with(|| a.id.cmp(&b.id)));
            Ok(events)
        }
    }

    fn require_id(label: &str, value: &str) -> Result<(), AutonomousStoreError> {
        if value.trim().is_empty() {
            return Err(AutonomousStoreError::Invalid(format!("{label} must not be empty")));
        }
        Ok(())
    }

    fn goal_key(id: &str) -> String { format!("autonomous:goal:{id}") }
    fn plan_key(id: &str) -> String { format!("autonomous:plan:{id}") }
    fn event_key(id: &str) -> String { format!("autonomous:event:{id}") }
    fn rule_key(id: &str) -> String { format!("autonomous:event_rule:{id}") }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        fn temporary_path(label: &str) -> std::path::PathBuf {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            std::env::temp_dir().join(format!("iql-autonomous-{label}-{stamp}.idb"))
        }

        #[test]
        fn persists_goals_across_reopen_and_indexes_status() {
            let path = temporary_path("goal");
            {
                let store = AutonomousStore::open(&path).unwrap();
                let goal = PersistentGoal {
                    id: "g-1".into(), intent_id: "i-1".into(),
                    status: GoalStatus::Active, owner: "user-1".into(),
                    next_review_at: None,
                };
                store.save_goal(&goal).unwrap();
                assert_eq!(store.get_goal("g-1").unwrap().unwrap().id, "g-1");
                assert_eq!(store.goals_by_status(GoalStatus::Active).unwrap().len(), 1);
            }
            {
                let store = AutonomousStore::open(&path).unwrap();
                assert_eq!(store.get_goal("g-1").unwrap().unwrap().intent_id, "i-1");
            }
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
            let _ = std::fs::remove_file(format!("{}.lock", path.display()));
        }

        #[test]
        fn persists_plans_and_indexes_world_events() {
            let path = temporary_path("plan-event");
            let store = AutonomousStore::open(&path).unwrap();
            let plan = ExecutionPlan {
                id: "p-1".into(), goal_id: "g-1".into(), steps: vec![], approved: false,
            };
            store.save_plan(&plan).unwrap();
            assert_eq!(store.get_plan("p-1").unwrap().unwrap().goal_id, "g-1");
            let event = WorldEvent {
                id: "e-1".into(), event_type: "stock.low".into(), domain: "pharmacy".into(),
                facts: json!({"product_id":"P-1"}), occurred_at: "2026-12-06T10:00:00Z".into(),
            };
            store.append_event(&event).unwrap();
            assert_eq!(store.events_by_type("stock.low").unwrap().len(), 1);
            let rule = super::super::EventRule {
                id: "rule-1".into(), domain: "pharmacy".into(),
                event_type: "stock.low".into(), required_facts: std::collections::BTreeMap::new(),
            };
            store.save_event_rule(&rule).unwrap();
            assert_eq!(store.event_rules_by_domain("pharmacy").unwrap().len(), 1);
            assert_eq!(store.matching_event_rules(&event).unwrap(), vec!["rule-1".to_string()]);
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(format!("{}.snapshot", path.display()));
            let _ = std::fs::remove_file(format!("{}.lock", path.display()));
        }
    }
}
