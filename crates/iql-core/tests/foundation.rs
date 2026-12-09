use iql_core::{parse_query, Intent};
#[test]
fn parses_basic_intent_query() {
    let q = parse_query("FIND INTENTS\nWHERE DOMAIN = \"pharmacy\"\nLIMIT 25").unwrap();
    assert_eq!(q.limit, 25);
    assert!(q.expression.is_some());
}
#[test]
fn validates_intent() {
    let i = Intent { id:"i1".into(), domain:"school".into(), target:"student".into(), goal:"support learner".into(), priority:90, confidence:0.9, context:serde_json::json!({}), constraints:serde_json::json!({}), evidence:vec![], revision:1 };
    assert!(i.validate().is_ok());
}


#[test]
fn persists_intents_atomically_and_relations() {
    use iql_core::{Evidence, IntentRelation, RelationType, IqlDatabase};
    let path=std::env::temp_dir().join(format!("iql-foundation-{}.idb", std::process::id()));
    let db=IqlDatabase::open(&path).unwrap();
    let make=|id:&str| Intent {
        id:id.into(), domain:"pharmacy".into(), target:"stock".into(),
        goal:format!("review {id}"), priority:80, confidence:0.9,
        context:serde_json::json!({}), constraints:serde_json::json!({}),
        evidence:vec![Evidence{source:"test".into(),statement:"observed".into(),confidence:0.9,metadata:serde_json::json!({})}], revision:1
    };
    assert_eq!(db.put_intents_atomic(&[make("i-a"),make("i-b")]).unwrap(),2);
    db.put_relation(&IntentRelation {
        source_id:"i-a".into(), relation_type:RelationType::DependsOn,
        target_id:"i-b".into(), weight:0.8, metadata:serde_json::json!({})
    }).unwrap();
    assert_eq!(db.relations_from("i-a").unwrap().len(),1);
    drop(db);
    let _=std::fs::remove_file(&path);
    let _=std::fs::remove_file(format!("{}.snapshot",path.display()));
    let _=std::fs::remove_file(format!("{}.lock",path.display()));
}


#[test]
fn executes_iql_query_against_native_idb_and_returns_plan() {
    use iql_core::{Evidence, IqlDatabase};
    let path=std::env::temp_dir().join(format!("iql-query-{}.idb", std::process::id()));
    let db=IqlDatabase::open(&path).unwrap();
    for (id, domain, priority) in [("ph-1","pharmacy",90),("ph-2","pharmacy",40),("sc-1","school",95)] {
        db.put_intent(&Intent {
            id:id.into(), domain:domain.into(), target:"stock".into(),
            goal:"review records".into(), priority, confidence:0.9,
            context:serde_json::json!({}), constraints:serde_json::json!({}),
            evidence:vec![Evidence { source:"test".into(), statement:"fixture".into(), confidence:0.9, metadata:serde_json::json!({}) }],
            revision:1
        }).unwrap();
    }
    let query=iql_core::parse_query("FIND INTENTS\nWHERE DOMAIN = 'pharmacy' AND PRIORITY >= 80\nORDER BY PRIORITY DESC\nLIMIT 10").unwrap();
    let (items, plan)=db.query_intents(&query).unwrap();
    assert_eq!(items.len(),1);
    assert_eq!(items[0].id,"ph-1");
    assert!(plan.matched_documents >= 1);
    assert!(plan.used_indexes.iter().any(|x| x=="domain"));
    drop(db);
    let _=std::fs::remove_file(&path);
    let _=std::fs::remove_file(format!("{}.snapshot",path.display()));
    let _=std::fs::remove_file(format!("{}.lock",path.display()));
}

#[test]
fn explain_query_returns_native_plan_without_decoding_results() {
    use iql_core::IqlDatabase;
    let path=std::env::temp_dir().join(format!("iql-explain-{}.idb", std::process::id()));
    let db=IqlDatabase::open(&path).unwrap();
    let query=iql_core::parse_query("FIND INTENTS\nWHERE DOMAIN = 'pharmacy'\nLIMIT 5").unwrap();
    let plan=db.explain_intents(&query).unwrap();
    assert_eq!(plan.returned_documents,0);
    drop(db);
    let _=std::fs::remove_file(&path);
    let _=std::fs::remove_file(format!("{}.snapshot",path.display()));
    let _=std::fs::remove_file(format!("{}.lock",path.display()));
}
