use iql_natural::{
    draft_to_candidate, InterpretationContext, InterpretationRequest,
    NaturalLanguageProvider, RuleBasedNaturalInterpreter,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let context = InterpretationContext {
        tenant_id: "pharmacy-tenant".into(),
        actor_id: "operator-1".into(),
        locale: "fr-FR".into(),
        policies: vec!["purchases-require-approval".into()],
    };
    let request = InterpretationRequest {
        statement: "Je veux réapprovisionner le stock de médicaments, c'est urgent.".into(),
        domain_hint: None,
        target_hint: None,
        intent_id: None,
        priority: None,
    };
    let provider = RuleBasedNaturalInterpreter;
    let draft = provider.understand(&request, &context)?;
    let candidate = draft_to_candidate(&request, &context, draft)?;
    println!("{}", serde_json::to_string_pretty(&candidate)?);
    Ok(())
}
