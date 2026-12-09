//! Intent, relation and IQL evaluation logic for the IQLP server (parity with the Python v8.1 server).
//!
//! Everything here is pure (no I/O): the server loads intents/relations from the tenant's documents,
//! calls these functions, and writes results back. Storage layout inside a tenant database:
//! * `intent:<id>`                              — one Intent JSON document
//! * `relation:<len(src)>:<src>:<TYPE>:<tgt>`   — one IntentRelation JSON document
//! * `_sys:token:<name>`                        — API token record (reserved, never exposed by `document.*`)
use crate::query_ops::{get_path, parse_path, scalar_cmp, total_cmp, values_equal};
use iql_core::{parse_query, Expr, Intent, IntentRelation, Operator, Predicate, RelationType, Scalar};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub const INTENT_PREFIX: &str = "intent:";
pub const RELATION_PREFIX: &str = "relation:";
pub const RESERVED_PREFIX: &str = "_sys:";

const INTENT_KEYS: [&str; 10] = [
    "id", "domain", "target", "goal", "priority", "confidence", "context", "constraints", "evidence", "revision",
];
/// Top-level fields an IQL statement may reference (dot paths below `context`/`constraints` are allowed).
const QUERY_FIELDS: [&str; 9] = [
    "id", "domain", "target", "goal", "priority", "confidence", "revision", "context", "constraints",
];

pub fn intent_doc_id(id: &str) -> String {
    format!("{INTENT_PREFIX}{id}")
}

pub fn relation_name(kind: &RelationType) -> String {
    serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

pub fn parse_relation_type(name: &str) -> Result<RelationType, String> {
    serde_json::from_value(Value::String(name.to_string())).map_err(|_| format!("unsupported relation type: {name}"))
}

pub fn relation_doc_id(source: &str, kind: &RelationType, target: &str) -> String {
    format!("{RELATION_PREFIX}{}:{}:{}:{}", source.len(), source, relation_name(kind), target)
}

// ---------------------------------------------------------------------------------------------
// Intents and relations: validation and JSON shape
// ---------------------------------------------------------------------------------------------

/// Parse and validate an intent object. Unknown keys are rejected (like Python's `Intent(**payload)`).
pub fn parse_intent(value: &Value) -> Result<Intent, String> {
    let object = value.as_object().ok_or("intent must be an object")?;
    if let Some(unknown) = object.keys().find(|key| !INTENT_KEYS.contains(&key.as_str())) {
        return Err(format!("unknown intent field: {unknown}"));
    }
    let mut intent: Intent = serde_json::from_value(value.clone()).map_err(|e| format!("invalid intent: {e}"))?;
    if intent.context.is_null() {
        intent.context = json!({});
    }
    if intent.constraints.is_null() {
        intent.constraints = json!({});
    }
    if !intent.context.is_object() || !intent.constraints.is_object() {
        return Err("context and constraints must be objects".into());
    }
    intent.validate().map_err(|e| e.to_string())?;
    Ok(intent)
}

/// JSON shape returned to clients (identical field set to Python's `Intent.to_dict`).
pub fn intent_to_value(intent: &Intent) -> Value {
    let mut value = serde_json::to_value(intent).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        for key in ["context", "constraints"] {
            if map.get(key).map_or(false, Value::is_null) {
                map.insert(key.to_string(), json!({}));
            }
        }
    }
    value
}

pub fn relation_to_value(relation: &IntentRelation) -> Value {
    json!({
        "source_id": relation.source_id,
        "relation_type": relation_name(&relation.relation_type),
        "target_id": relation.target_id,
        "weight": relation.weight,
        "metadata": if relation.metadata.is_null() { json!({}) } else { relation.metadata.clone() },
    })
}

pub fn parse_relation(payload: &Value) -> Result<IntentRelation, String> {
    let text = |key: &str| -> Result<String, String> {
        payload.get(key).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_owned)
            .ok_or_else(|| format!("missing {key}"))
    };
    let source_id = text("source_id")?;
    let target_id = text("target_id")?;
    let relation_type = parse_relation_type(&text("relation_type")?)?;
    if source_id == target_id {
        return Err("self-relations are not allowed".into());
    }
    let weight = match payload.get("weight") {
        None | Some(Value::Null) => 1.0,
        Some(value) => value.as_f64().ok_or("weight must be a number")?,
    };
    if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
        return Err("weight must be between 0 and 1".into());
    }
    let metadata = match payload.get("metadata") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return Err("metadata must be an object".into()),
    };
    Ok(IntentRelation { source_id, relation_type, target_id, weight, metadata })
}

// ---------------------------------------------------------------------------------------------
// intent.list
// ---------------------------------------------------------------------------------------------

/// `intent.list`: sorted by priority (descending) then id, optional domain filter, paginated.
pub fn list_intents(intents: &[Intent], domain: Option<&str>, limit: usize, offset: usize) -> (usize, Vec<Value>) {
    let mut items: Vec<&Intent> = intents.iter().filter(|i| domain.map_or(true, |d| i.domain == d)).collect();
    items.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
    let total = items.len();
    let page = items.into_iter().skip(offset).take(limit).map(intent_to_value).collect();
    (total, page)
}

// ---------------------------------------------------------------------------------------------
// IQL: normalisation, evaluation, explain
// ---------------------------------------------------------------------------------------------

/// Split on whitespace outside quotes, keeping quoted text (and its quotes) inside one word.
fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in text.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            current.push(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Allow one-line `FIND INTENTS ...` statements: put each clause on its own line (quote-aware),
/// like Python's `normalize`. Multi-line statements are returned unchanged.
pub fn normalize(text: &str) -> String {
    let trimmed = text.trim().trim_end_matches(';').trim();
    if trimmed.contains('\n') {
        return trimmed.to_string();
    }
    let words = split_words(trimmed);
    let is_header = words.len() >= 2 && words[0].eq_ignore_ascii_case("FIND") && words[1].eq_ignore_ascii_case("INTENTS");
    if !is_header {
        return trimmed.to_string();
    }
    let mut lines: Vec<String> = vec!["FIND INTENTS".to_string()];
    let mut index = 2;
    while index < words.len() {
        let upper = words[index].to_ascii_uppercase();
        let next = words.get(index + 1).map(|w| w.to_ascii_uppercase());
        let starts_clause = upper == "WHERE"
            || upper == "LIMIT"
            || (upper == "ORDER" && next.as_deref() == Some("BY"))
            || (upper == "FOLLOW" && next.as_deref() == Some("RELATION"));
        if starts_clause || lines.len() == 1 {
            lines.push(words[index].clone());
        } else if let Some(last) = lines.last_mut() {
            last.push(' ');
            last.push_str(&words[index]);
        }
        index += 1;
    }
    lines.join("\n")
}

fn scalar_to_value(scalar: &Scalar) -> Result<Value, String> {
    Ok(match scalar {
        Scalar::Null(_) => Value::Null,
        Scalar::Bool(b) => Value::Bool(*b),
        Scalar::Text(t) => Value::String(t.clone()),
        Scalar::Number(n) => {
            if n.fract() == 0.0 && n.abs() < 9.0e15 {
                json!(*n as i64)
            } else {
                json!(*n)
            }
        }
        Scalar::Parameter { name } => return Err(format!("unbound parameter ${name}")),
    })
}

fn operator_name(operator: Operator) -> &'static str {
    match operator {
        Operator::Eq => "eq",
        Operator::NotEq => "ne",
        Operator::Gt => "gt",
        Operator::Gte => "gte",
        Operator::Lt => "lt",
        Operator::Lte => "lte",
        Operator::Contains => "contains",
        Operator::In => "in",
    }
}

fn check_expression(expr: &Expr) -> Result<(), String> {
    match expr {
        Expr::Predicate(p) => {
            check_field(&p.field)?;
            for value in &p.values {
                scalar_to_value(value)?;
            }
            if p.values.is_empty() {
                return Err("predicate has no value".into());
            }
            Ok(())
        }
        Expr::And(items) | Expr::Or(items) => items.iter().try_for_each(check_expression),
        Expr::Not(item) => check_expression(item),
    }
}

fn check_field(field: &str) -> Result<(), String> {
    let top = field.split('.').next().unwrap_or("");
    if !QUERY_FIELDS.contains(&top) {
        return Err(format!("Unsupported field: {field}"));
    }
    if parse_path(field).is_err() {
        return Err(format!("invalid field: {field}"));
    }
    Ok(())
}

fn eval_predicate(predicate: &Predicate, document: &Value) -> bool {
    let Ok(path) = parse_path(&predicate.field) else { return false; };
    let found = get_path(document, &path);
    let values: Vec<Value> = match predicate.values.iter().map(scalar_to_value).collect::<Result<_, _>>() {
        Ok(values) => values,
        Err(_) => return false,
    };
    let Some(first) = values.first() else { return false; };
    let equals = |candidate: &Value| match found {
        Some(v) => values_equal(v, candidate),
        None => candidate.is_null(),
    };
    let ordered = |accept: fn(Ordering) -> bool| found.and_then(|v| scalar_cmp(v, first)).map_or(false, accept);
    match predicate.operator {
        Operator::Eq => equals(first),
        Operator::NotEq => !equals(first),
        Operator::Gt => ordered(|o| o == Ordering::Greater),
        Operator::Gte => ordered(|o| o != Ordering::Less),
        Operator::Lt => ordered(|o| o == Ordering::Less),
        Operator::Lte => ordered(|o| o != Ordering::Greater),
        Operator::In => values.iter().any(equals),
        Operator::Contains => match (found, first) {
            (Some(Value::String(text)), Value::String(needle)) => text.contains(needle.as_str()),
            (Some(Value::Array(items)), needle) => items.iter().any(|item| values_equal(item, needle)),
            (Some(Value::Object(map)), Value::String(key)) => map.contains_key(key.as_str()),
            _ => false,
        },
    }
}

fn eval_expression(expr: &Expr, document: &Value) -> bool {
    match expr {
        Expr::Predicate(p) => eval_predicate(p, document),
        Expr::And(items) => items.iter().all(|item| eval_expression(item, document)),
        Expr::Or(items) => items.iter().any(|item| eval_expression(item, document)),
        Expr::Not(item) => !eval_expression(item, document),
    }
}

fn describe(expr: &Expr) -> Value {
    match expr {
        Expr::Predicate(p) => {
            let values: Vec<Value> = p.values.iter().map(|v| scalar_to_value(v).unwrap_or(Value::Null)).collect();
            let value = if p.operator == Operator::In { Value::Array(values) } else { values.into_iter().next().unwrap_or(Value::Null) };
            json!({"type": "predicate", "field": p.field, "operator": operator_name(p.operator), "value": value})
        }
        Expr::And(items) => json!({"type": "and", "children": items.iter().map(describe).collect::<Vec<_>>()}),
        Expr::Or(items) => json!({"type": "or", "children": items.iter().map(describe).collect::<Vec<_>>()}),
        Expr::Not(item) => json!({"type": "not", "child": describe(item)}),
    }
}

pub struct QueryOutcome {
    pub roots: Vec<Intent>,
    pub related: Vec<Intent>,
    pub plan: Value,
}

fn base_plan(query: &iql_core::IqlQuery) -> serde_json::Map<String, Value> {
    let mut plan = serde_json::Map::new();
    plan.insert("language".into(), json!("IQL-native"));
    plan.insert("execution".into(), json!("native-intent-query"));
    plan.insert("expression".into(), query.expression.as_ref().map_or(Value::Null, describe));
    plan.insert("relation_traversal".into(), json!({
        "enabled": query.follow_relation.is_some(),
        "relation_type": query.follow_relation,
        "depth": if query.follow_relation.is_some() { query.depth as u64 } else { 0 },
    }));
    plan.insert("order_by".into(), json!(query.order_by.clone().unwrap_or_else(|| "priority".into())));
    plan.insert("descending".into(), json!(query.descending));
    plan.insert("limit".into(), json!(query.limit));
    plan.insert("conflict_diagnostics".into(), json!("declared CONFLICTS_WITH edges only"));
    plan
}

fn parse_statement(source: &str) -> Result<iql_core::IqlQuery, String> {
    if source.trim().is_empty() {
        return Err("query must be a non-empty string".into());
    }
    let query = parse_query(&normalize(source)).map_err(|e| e.to_string())?;
    if let Some(expression) = &query.expression {
        check_expression(expression)?;
    }
    if let Some(field) = &query.order_by {
        check_field(field)?;
    }
    if let Some(kind) = &query.follow_relation {
        parse_relation_type(kind)?;
    }
    Ok(query)
}

/// `intent.query` with `explain: true` — plan only, nothing executed.
pub fn explain_statement(source: &str) -> Result<Value, String> {
    let query = parse_statement(source)?;
    Ok(Value::Object(base_plan(&query)))
}

/// Execute one `FIND INTENTS` statement over the given intents and relations.
pub fn execute_statement(source: &str, intents: &[Intent], relations: &[IntentRelation]) -> Result<QueryOutcome, String> {
    let query = parse_statement(source)?;
    let order_field = query.order_by.clone().unwrap_or_else(|| "priority".into());
    let order_path = parse_path(&order_field).map_err(|e| e.0)?;
    let mut candidates: Vec<(&Intent, Value)> = intents
        .iter()
        .map(|intent| (intent, serde_json::to_value(intent).unwrap_or(Value::Null)))
        .filter(|(_, document)| query.expression.as_ref().map_or(true, |e| eval_expression(e, document)))
        .collect();
    candidates.sort_by(|(a, va), (b, vb)| {
        let ordering = total_cmp(get_path(va, &order_path), get_path(vb, &order_path));
        let ordering = if query.descending { ordering.reverse() } else { ordering };
        ordering.then_with(|| a.id.cmp(&b.id))
    });
    let candidate_count = candidates.len();
    let roots: Vec<Intent> = candidates.into_iter().take(query.limit).map(|(intent, _)| intent.clone()).collect();
    let by_id: HashMap<&str, &Intent> = intents.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut seen: HashSet<String> = roots.iter().map(|i| i.id.clone()).collect();
    let mut related: Vec<Intent> = Vec::new();
    if let Some(kind) = &query.follow_relation {
        let mut outgoing: HashMap<&str, Vec<&str>> = HashMap::new();
        for relation in relations.iter().filter(|r| &relation_name(&r.relation_type) == kind) {
            outgoing.entry(relation.source_id.as_str()).or_default().push(relation.target_id.as_str());
        }
        let mut frontier: Vec<String> = roots.iter().map(|i| i.id.clone()).collect();
        for _ in 0..query.depth {
            let mut next = Vec::new();
            for id in &frontier {
                for target in outgoing.get(id.as_str()).into_iter().flatten() {
                    if let Some(intent) = by_id.get(target) {
                        if seen.insert(intent.id.clone()) {
                            related.push((*intent).clone());
                            next.push(intent.id.clone());
                        }
                    }
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
    }
    let conflicts: Vec<Value> = relations
        .iter()
        .filter(|r| r.relation_type == RelationType::ConflictsWith && seen.contains(&r.source_id) && seen.contains(&r.target_id))
        .map(|r| json!({"source_id": r.source_id, "target_id": r.target_id, "type": "declared-conflict"}))
        .collect();
    let mut plan = base_plan(&query);
    plan.insert("candidate_count".into(), json!(candidate_count));
    plan.insert("returned_roots".into(), json!(roots.len()));
    plan.insert("returned_related".into(), json!(related.len()));
    plan.insert("declared_conflicts".into(), Value::Array(conflicts));
    Ok(QueryOutcome { roots, related, plan: Value::Object(plan) })
}

/// `intent.explain`: the stored intent plus its declared relations and conflicts.
pub fn explain_intent(intent: &Intent, relations: &[IntentRelation]) -> Value {
    let outgoing: Vec<Value> = relations.iter().filter(|r| r.source_id == intent.id).map(relation_to_value).collect();
    let incoming: Vec<Value> = relations.iter().filter(|r| r.target_id == intent.id).map(relation_to_value).collect();
    let conflicts: Vec<Value> = relations
        .iter()
        .filter(|r| r.relation_type == RelationType::ConflictsWith && (r.source_id == intent.id || r.target_id == intent.id))
        .map(|r| json!({"source_id": r.source_id, "target_id": r.target_id, "type": "declared-conflict"}))
        .collect();
    json!({
        "intent": intent_to_value(intent),
        "explanation": {"outgoing": outgoing, "incoming": incoming, "declared_conflicts": conflicts},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intent(id: &str, domain: &str, priority: u8, context: Value) -> Intent {
        parse_intent(&json!({"id": id, "domain": domain, "target": "T", "goal": format!("goal {id}"), "priority": priority, "context": context})).unwrap()
    }

    fn sample() -> Vec<Intent> {
        vec![
            intent("a", "users", 90, json!({"role": "admin", "tags": ["x", "y"]})),
            intent("b", "users", 40, json!({"role": "user"})),
            intent("c", "dons", 70, json!({"montant": 250})),
            intent("d", "dons", 70, json!({"montant": 10})),
        ]
    }

    fn rel(source: &str, kind: &str, target: &str) -> IntentRelation {
        parse_relation(&json!({"source_id": source, "relation_type": kind, "target_id": target})).unwrap()
    }

    #[test]
    fn normalize_splits_one_line_statements_outside_quotes() {
        let text = "FIND INTENTS WHERE DOMAIN = 'a ORDER BY b' AND PRIORITY >= 90 ORDER BY priority DESC LIMIT 5;";
        assert_eq!(
            normalize(text),
            "FIND INTENTS\nWHERE DOMAIN = 'a ORDER BY b' AND PRIORITY >= 90\nORDER BY priority DESC\nLIMIT 5"
        );
        let multi = "FIND INTENTS\nWHERE DOMAIN = 'x'";
        assert_eq!(normalize(multi), multi);
        assert_eq!(normalize("FIND INTENTS"), "FIND INTENTS");
    }

    #[test]
    fn intent_validation_matches_python_rules() {
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g"})).is_ok());
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g", "priority": 101})).is_err());
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g", "confidence": 1.5})).is_err());
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g", "revision": 0})).is_err());
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g", "bogus": 1})).is_err());
        assert!(parse_intent(&json!({"id": "x", "domain": "", "target": "t", "goal": "g"})).is_err());
        assert!(parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g", "context": []})).is_err());
        let value = intent_to_value(&parse_intent(&json!({"id": "x", "domain": "d", "target": "t", "goal": "g"})).unwrap());
        assert_eq!(value["context"], json!({}));
        assert_eq!(value["priority"], 50);
        assert_eq!(value["revision"], 1);
    }

    #[test]
    fn relation_validation() {
        assert!(parse_relation(&json!({"source_id": "a", "relation_type": "DEPENDS_ON", "target_id": "b", "weight": 0.5})).is_ok());
        assert!(parse_relation(&json!({"source_id": "a", "relation_type": "DEPENDS_ON", "target_id": "a"})).is_err());
        assert!(parse_relation(&json!({"source_id": "a", "relation_type": "NOPE", "target_id": "b"})).is_err());
        assert!(parse_relation(&json!({"source_id": "a", "relation_type": "SUPPORTS", "target_id": "b", "weight": 2})).is_err());
        assert!(parse_relation(&json!({"source_id": "a", "target_id": "b"})).is_err());
        let r = rel("a", "SUPPORTS", "b");
        assert_eq!(relation_to_value(&r)["relation_type"], "SUPPORTS");
        assert_eq!(relation_to_value(&r)["weight"], 1.0);
        assert_eq!(relation_doc_id("a", &r.relation_type, "b"), "relation:1:a:SUPPORTS:b");
    }

    #[test]
    fn list_sorts_by_priority_then_id_and_paginates() {
        let (total, page) = list_intents(&sample(), None, 10, 0);
        let ids: Vec<&str> = page.iter().map(|v| v["id"].as_str().unwrap()).collect();
        assert_eq!((total, ids), (4, vec!["a", "c", "d", "b"]));
        let (total, page) = list_intents(&sample(), Some("dons"), 1, 1);
        assert_eq!((total, page.len(), page[0]["id"].as_str().unwrap()), (2, 1, "d"));
    }

    #[test]
    fn query_filters_orders_and_limits() {
        let out = execute_statement("FIND INTENTS WHERE DOMAIN = 'users' AND PRIORITY >= 50", &sample(), &[]).unwrap();
        assert_eq!(out.roots.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["a"]);
        let out = execute_statement("FIND INTENTS WHERE NOT DOMAIN = 'users' ORDER BY priority ASC LIMIT 1", &sample(), &[]).unwrap();
        assert_eq!(out.roots[0].id, "c");
        assert_eq!(out.plan["candidate_count"], 2);
        let out = execute_statement("FIND INTENTS WHERE context.montant > 100", &sample(), &[]).unwrap();
        assert_eq!(out.roots.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["c"]);
        let out = execute_statement("FIND INTENTS WHERE context.role IN ('admin', 'guest')", &sample(), &[]).unwrap();
        assert_eq!(out.roots.len(), 1);
        let out = execute_statement("FIND INTENTS WHERE context.tags CONTAINS 'y'", &sample(), &[]).unwrap();
        assert_eq!(out.roots[0].id, "a");
        let out = execute_statement("FIND INTENTS", &sample(), &[]).unwrap();
        assert_eq!(out.roots.len(), 4);
        assert_eq!(out.roots[0].id, "a"); // priority desc, ties by id
        assert_eq!(out.plan["order_by"], "priority");
    }

    #[test]
    fn query_rejects_bad_fields_syntax_and_unbound_parameters() {
        assert!(execute_statement("FIND INTENTS WHERE colour = 'red'", &sample(), &[]).is_err());
        assert!(execute_statement("SELECT * FROM intents", &sample(), &[]).is_err());
        assert!(execute_statement("", &sample(), &[]).is_err());
        assert!(execute_statement("FIND INTENTS WHERE DOMAIN = $d", &sample(), &[]).is_err());
        assert!(execute_statement("FIND INTENTS ORDER BY colour DESC", &sample(), &[]).is_err());
        assert!(execute_statement("FIND INTENTS FOLLOW RELATION NOPE", &sample(), &[]).is_err());
    }

    #[test]
    fn follow_relation_walks_outgoing_edges_to_the_requested_depth() {
        let relations = vec![rel("a", "DEPENDS_ON", "b"), rel("b", "DEPENDS_ON", "c"), rel("a", "CONFLICTS_WITH", "d"), rel("c", "SUPPORTS", "d")];
        let one = execute_statement("FIND INTENTS WHERE id = 'a' FOLLOW RELATION DEPENDS_ON", &sample(), &relations).unwrap();
        assert_eq!(one.related.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["b"]);
        let two = execute_statement("FIND INTENTS WHERE id = 'a' FOLLOW RELATION DEPENDS_ON DEPTH 2", &sample(), &relations).unwrap();
        assert_eq!(two.related.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["b", "c"]);
        assert_eq!(two.plan["relation_traversal"]["depth"], 2);
        assert_eq!(two.plan["declared_conflicts"].as_array().unwrap().len(), 0); // d is not in the result
        let all = execute_statement("FIND INTENTS FOLLOW RELATION DEPENDS_ON", &sample(), &relations).unwrap();
        assert_eq!(all.plan["declared_conflicts"].as_array().unwrap().len(), 1); // a CONFLICTS_WITH d, both returned
    }

    #[test]
    fn explain_statement_describes_the_expression_without_executing() {
        let plan = explain_statement("FIND INTENTS WHERE DOMAIN = 'users' AND PRIORITY >= 50 LIMIT 3").unwrap();
        assert_eq!(plan["expression"]["type"], "and");
        assert_eq!(plan["expression"]["children"][0]["operator"], "eq");
        assert_eq!(plan["limit"], 3);
        assert!(plan.get("candidate_count").is_none());
    }

    #[test]
    fn explain_intent_lists_relations_and_conflicts() {
        let relations = vec![rel("a", "DEPENDS_ON", "b"), rel("c", "CONFLICTS_WITH", "a")];
        let a = sample().remove(0);
        let explained = explain_intent(&a, &relations);
        assert_eq!(explained["explanation"]["outgoing"].as_array().unwrap().len(), 1);
        assert_eq!(explained["explanation"]["incoming"].as_array().unwrap().len(), 1);
        assert_eq!(explained["explanation"]["declared_conflicts"].as_array().unwrap().len(), 1);
    }
}
