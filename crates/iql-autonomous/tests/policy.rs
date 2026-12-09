use iql_autonomous::{AutonomousCoordinator, ExecutionPlan, PlanStep, AutonomousError};
#[test]
fn execution_requires_approval() {
    let p=ExecutionPlan{id:"p".into(),goal_id:"g".into(),steps:vec![PlanStep{id:"s".into(),description:"prepare".into(),depends_on:vec![],action_id:None,required_permissions:vec![]}],approved:false};
    assert!(matches!(AutonomousCoordinator::authorize_execution(&p),Err(AutonomousError::ApprovalRequired)));
}
