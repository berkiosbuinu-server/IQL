//! Server-side query, count and aggregate evaluation over JSON documents.
//!
//! These operations scan the tenant's logical documents visible at one MVCC snapshot and evaluate
//! predicates in memory. They are **not index-accelerated**: cost is linear in the number of
//! documents of the tenant (documents outside the requested id prefix are skipped before decoding).
//!
//! Semantics (also documented in `docs/IDB_QUERY_2.3.0.md`):
//! * Field paths use dots: `address.city`, `lines.0.amount` (numeric segment = array index).
//! * `eq`/`ne`/`gt`/`gte`/`lt`/`lte` compare numbers with numbers (integers and floats together),
//!   strings with strings (byte order), booleans with booleans. Other combinations never order;
//!   `eq` is then false and `ne` true. A missing field makes `eq`, `gt`, `gte`, `lt`, `lte`, `in`,
//!   `contains` and `prefix` false, and `ne` true.
//! * `in` takes an array; `contains` is a case-insensitive substring test on strings or an
//!   element test on arrays; `prefix` is a string prefix test; `exists` tests presence of a non-null value.
//! * Sorting: null < bool < number < string < array < object; a missing field sorts after everything
//!   (first when descending). Ties are broken by document id, so results are deterministic.
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::HashMap;

pub const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIMIT: usize = 1000;
const MAX_PREDICATES: usize = 32;
const MAX_SORT_KEYS: usize = 8;
const MAX_GROUP_FIELDS: usize = 4;
const MAX_AGGREGATES: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryError(pub String);

fn qe<T>(message: impl Into<String>) -> Result<T, QueryError> {
    Err(QueryError(message.into()))
}

/// A decoded document: application id (tenant prefix removed) and JSON value.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub id: String,
    pub value: Value,
}

pub type Path = Vec<String>;

pub fn parse_path(text: &str) -> Result<Path, QueryError> {
    if text.is_empty() || text.len() > 256 {
        return qe("field must be a non-empty path of at most 256 characters");
    }
    let segments: Vec<String> = text.split('.').map(|s| s.to_string()).collect();
    if segments.iter().any(|s| s.is_empty()) {
        return qe(format!("field path '{text}' contains an empty segment"));
    }
    Ok(segments)
}

pub fn get_path<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        current = match current {
            Value::Object(map) => map.get(segment.as_str())?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

// ---------------------------------------------------------------------------------------------
// Comparison helpers
// ---------------------------------------------------------------------------------------------

/// Ordering between two comparable JSON scalars (number/number, string/string, bool/bool).
pub(crate) fn scalar_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(i), Some(j)) = (x.as_i64(), y.as_i64()) {
                return Some(i.cmp(&j));
            }
            let fx = x.as_f64()?;
            let fy = y.as_f64()?;
            fx.partial_cmp(&fy)
        }
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

pub(crate) fn values_equal(a: &Value, b: &Value) -> bool {
    match scalar_cmp(a, b) {
        Some(ordering) => ordering == Ordering::Equal,
        None => a == b,
    }
}

fn type_rank(value: &Value) -> u8 {
    match value {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(_) => 3,
        Value::Array(_) => 4,
        Value::Object(_) => 5,
    }
}

/// Total order used for sorting and group ordering (missing values are the largest).
pub fn total_cmp(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let rank_x = type_rank(x);
            let rank_y = type_rank(y);
            if rank_x != rank_y {
                return rank_x.cmp(&rank_y);
            }
            match scalar_cmp(x, y) {
                Some(ordering) => ordering,
                None => x.to_string().cmp(&y.to_string()),
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Predicates
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
    In,
    Contains,
    Prefix,
    Exists,
}

#[derive(Debug, Clone)]
pub struct Predicate {
    path: Path,
    op: Op,
    value: Value,
}

impl Predicate {
    pub fn matches(&self, document: &Value) -> bool {
        let found = get_path(document, &self.path);
        match self.op {
            Op::Exists => {
                let wanted = self.value.as_bool().unwrap_or(true);
                let present = match found {
                    Some(v) => !v.is_null(),
                    None => false,
                };
                present == wanted
            }
            Op::Eq => match found {
                Some(v) => values_equal(v, &self.value),
                None => false,
            },
            Op::Ne => match found {
                Some(v) => !values_equal(v, &self.value),
                None => true,
            },
            Op::Gt | Op::Gte | Op::Lt | Op::Lte => {
                let ordering = match found {
                    Some(v) => scalar_cmp(v, &self.value),
                    None => None,
                };
                match ordering {
                    None => false,
                    Some(o) => match self.op {
                        Op::Gt => o == Ordering::Greater,
                        Op::Gte => o != Ordering::Less,
                        Op::Lt => o == Ordering::Less,
                        _ => o != Ordering::Greater,
                    },
                }
            }
            Op::In => match (found, self.value.as_array()) {
                (Some(v), Some(list)) => list.iter().any(|candidate| values_equal(v, candidate)),
                _ => false,
            },
            Op::Contains => match (found, &self.value) {
                (Some(Value::String(text)), Value::String(needle)) => text.to_lowercase().contains(&needle.to_lowercase()),
                (Some(Value::Array(items)), needle) => items.iter().any(|item| values_equal(item, needle)),
                _ => false,
            },
            Op::Prefix => match (found, &self.value) {
                (Some(Value::String(text)), Value::String(prefix)) => text.starts_with(prefix.as_str()),
                _ => false,
            },
        }
    }
}

fn parse_op(name: &str) -> Result<Op, QueryError> {
    match name {
        "eq" => Ok(Op::Eq),
        "ne" => Ok(Op::Ne),
        "gt" => Ok(Op::Gt),
        "gte" => Ok(Op::Gte),
        "lt" => Ok(Op::Lt),
        "lte" => Ok(Op::Lte),
        "in" => Ok(Op::In),
        "contains" => Ok(Op::Contains),
        "prefix" => Ok(Op::Prefix),
        "exists" => Ok(Op::Exists),
        other => qe(format!("unsupported operator '{other}'")),
    }
}

pub fn parse_predicates(raw: Option<&Value>) -> Result<Vec<Predicate>, QueryError> {
    let Some(raw) = raw else { return Ok(Vec::new()); };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let items = match raw.as_array() {
        Some(items) => items,
        None => return qe("where must be an array of predicates"),
    };
    if items.len() > MAX_PREDICATES {
        return qe(format!("where may contain at most {MAX_PREDICATES} predicates"));
    }
    let mut predicates = Vec::with_capacity(items.len());
    for item in items {
        let field = match item.get("field").and_then(Value::as_str) {
            Some(field) => field,
            None => return qe("each predicate requires a string 'field'"),
        };
        let op_name = match item.get("op").and_then(Value::as_str) {
            Some(name) => name,
            None => return qe("each predicate requires a string 'op'"),
        };
        let op = parse_op(op_name)?;
        let value = match item.get("value") {
            Some(value) => value.clone(),
            None if op == Op::Exists => Value::Bool(true),
            None => return qe(format!("predicate '{op_name}' on '{field}' requires 'value'")),
        };
        if op == Op::In && !value.is_array() {
            return qe("operator 'in' requires an array value");
        }
        if op == Op::Prefix && !value.is_string() {
            return qe("operator 'prefix' requires a string value");
        }
        predicates.push(Predicate { path: parse_path(field)?, op, value });
    }
    Ok(predicates)
}

// ---------------------------------------------------------------------------------------------
// Query (filter + sort + paginate)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SortKey {
    path: Path,
    descending: bool,
}

pub fn parse_order_by(raw: Option<&Value>) -> Result<Vec<SortKey>, QueryError> {
    let Some(raw) = raw else { return Ok(Vec::new()); };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let single;
    let items: &[Value] = match raw {
        Value::Array(items) => items.as_slice(),
        Value::Object(_) => {
            single = [raw.clone()];
            &single
        }
        _ => return qe("order_by must be an object or an array of objects"),
    };
    if items.len() > MAX_SORT_KEYS {
        return qe(format!("order_by may contain at most {MAX_SORT_KEYS} keys"));
    }
    let mut keys = Vec::with_capacity(items.len());
    for item in items {
        let field = match item.get("field").and_then(Value::as_str) {
            Some(field) => field,
            None => return qe("each order_by key requires a string 'field'"),
        };
        let descending = item.get("desc").and_then(Value::as_bool).unwrap_or(false);
        keys.push(SortKey { path: parse_path(field)?, descending });
    }
    Ok(keys)
}

pub fn parse_prefix(payload: &Value) -> Result<Option<String>, QueryError> {
    match payload.get("prefix") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(prefix)) => Ok(Some(prefix.clone())),
        Some(_) => qe("prefix must be a string"),
    }
}

#[derive(Debug, Clone)]
pub struct QuerySpec {
    pub prefix: Option<String>,
    pub predicates: Vec<Predicate>,
    pub order: Vec<SortKey>,
    pub limit: usize,
    pub offset: usize,
}

impl QuerySpec {
    pub fn from_payload(payload: &Value) -> Result<Self, QueryError> {
        let limit = match payload.get("limit") {
            None | Some(Value::Null) => DEFAULT_LIMIT,
            Some(value) => match value.as_u64() {
                Some(n) if n >= 1 && n <= MAX_LIMIT as u64 => n as usize,
                _ => return qe(format!("limit must be an integer between 1 and {MAX_LIMIT}")),
            },
        };
        let offset = match payload.get("offset") {
            None | Some(Value::Null) => 0,
            Some(value) => match value.as_u64() {
                Some(n) => n as usize,
                None => return qe("offset must be an unsigned integer"),
            },
        };
        Ok(Self {
            prefix: parse_prefix(payload)?,
            predicates: parse_predicates(payload.get("where"))?,
            order: parse_order_by(payload.get("order_by"))?,
            limit,
            offset,
        })
    }
}

pub fn matches_all(predicates: &[Predicate], document: &Value) -> bool {
    predicates.iter().all(|predicate| predicate.matches(document))
}

/// Reference (batch) implementation, kept for tests: the server uses the streaming `QueryCollector`.
/// Returns `(total matching documents, requested page)`.
#[cfg(test)]
pub fn run_query(spec: &QuerySpec, docs: Vec<Doc>) -> (usize, Vec<Doc>) {
    let mut matched: Vec<Doc> = docs.into_iter().filter(|doc| matches_all(&spec.predicates, &doc.value)).collect();
    let total = matched.len();
    matched.sort_by(|a, b| {
        for key in &spec.order {
            let ordering = total_cmp(get_path(&a.value, &key.path), get_path(&b.value, &key.path));
            let ordering = if key.descending { ordering.reverse() } else { ordering };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        a.id.cmp(&b.id)
    });
    let page: Vec<Doc> = matched.into_iter().skip(spec.offset).take(spec.limit).collect();
    (total, page)
}

/// Streaming form of [`run_query`]: documents are fed one at a time and only the ids and sort keys of the
/// *matching* documents are kept, so memory is O(matches), not O(payload bytes). The caller re-reads the
/// documents of the returned page. Ordering is identical to `run_query`.
pub struct QueryCollector<'a> {
    spec: &'a QuerySpec,
    matched: Vec<(String, Vec<Option<Value>>)>,
}

impl<'a> QueryCollector<'a> {
    pub fn new(spec: &'a QuerySpec) -> Self { Self { spec, matched: Vec::new() } }

    pub fn add(&mut self, doc: &Doc) {
        if matches_all(&self.spec.predicates, &doc.value) {
            let keys = self.spec.order.iter().map(|key| get_path(&doc.value, &key.path).cloned()).collect();
            self.matched.push((doc.id.clone(), keys));
        }
    }

    /// Returns `(total matching documents, ids of the requested page in order)`.
    pub fn finish(self) -> (usize, Vec<String>) {
        let Self { spec, mut matched } = self;
        let total = matched.len();
        matched.sort_by(|a, b| {
            for (index, key) in spec.order.iter().enumerate() {
                let ordering = total_cmp(a.1[index].as_ref(), b.1[index].as_ref());
                let ordering = if key.descending { ordering.reverse() } else { ordering };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            a.0.cmp(&b.0)
        });
        let page = matched.into_iter().skip(spec.offset).take(spec.limit).map(|(id, _)| id).collect();
        (total, page)
    }
}

#[cfg(test)]
pub fn count(predicates: &[Predicate], docs: &[Doc]) -> usize {
    docs.iter().filter(|doc| matches_all(predicates, &doc.value)).count()
}

// ---------------------------------------------------------------------------------------------
// Aggregation
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AggFn {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone)]
pub struct AggSpec {
    func: AggFn,
    path: Option<Path>,
    name: String,
}

#[derive(Debug, Clone)]
pub struct GroupField {
    name: String,
    path: Path,
}

pub fn parse_group_by(raw: Option<&Value>) -> Result<Vec<GroupField>, QueryError> {
    let Some(raw) = raw else { return Ok(Vec::new()); };
    let names: Vec<&str> = match raw {
        Value::Null => Vec::new(),
        Value::String(name) => vec![name.as_str()],
        Value::Array(items) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(name) => names.push(name),
                    None => return qe("group_by entries must be strings"),
                }
            }
            names
        }
        _ => return qe("group_by must be a string or an array of strings"),
    };
    if names.len() > MAX_GROUP_FIELDS {
        return qe(format!("group_by may contain at most {MAX_GROUP_FIELDS} fields"));
    }
    let mut fields = Vec::with_capacity(names.len());
    for name in names {
        fields.push(GroupField { name: name.to_string(), path: parse_path(name)? });
    }
    Ok(fields)
}

pub fn parse_aggregates(raw: Option<&Value>) -> Result<Vec<AggSpec>, QueryError> {
    let items: Vec<Value> = match raw {
        None | Some(Value::Null) => vec![json!({"fn": "count"})],
        Some(Value::Array(items)) if items.is_empty() => vec![json!({"fn": "count"})],
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return qe("aggregates must be an array of objects"),
    };
    if items.len() > MAX_AGGREGATES {
        return qe(format!("aggregates may contain at most {MAX_AGGREGATES} entries"));
    }
    let mut specs = Vec::with_capacity(items.len());
    for item in &items {
        let func_name = match item.get("fn").and_then(Value::as_str) {
            Some(name) => name,
            None => return qe("each aggregate requires a string 'fn'"),
        };
        let func = match func_name {
            "count" => AggFn::Count,
            "sum" => AggFn::Sum,
            "avg" => AggFn::Avg,
            "min" => AggFn::Min,
            "max" => AggFn::Max,
            other => return qe(format!("unsupported aggregate function '{other}'")),
        };
        let field = item.get("field").and_then(Value::as_str);
        if func != AggFn::Count && field.is_none() {
            return qe(format!("aggregate '{func_name}' requires a 'field'"));
        }
        let path = match field {
            Some(field) => Some(parse_path(field)?),
            None => None,
        };
        let name = match item.get("as").and_then(Value::as_str) {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => match field {
                Some(field) => format!("{}_{}", func_name, field.replace('.', "_")),
                None => func_name.to_string(),
            },
        };
        specs.push(AggSpec { func, path, name });
    }
    let mut seen = std::collections::HashSet::new();
    for spec in &specs {
        if !seen.insert(spec.name.clone()) {
            return qe(format!("duplicate aggregate name '{}'", spec.name));
        }
    }
    Ok(specs)
}

#[derive(Clone, Copy)]
enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    fn as_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(x) => x,
        }
    }
    fn add(self, other: Num) -> Num {
        match (self, other) {
            (Num::Int(a), Num::Int(b)) => match a.checked_add(b) {
                Some(sum) => Num::Int(sum),
                None => Num::Float(a as f64 + b as f64),
            },
            (a, b) => Num::Float(a.as_f64() + b.as_f64()),
        }
    }
    fn to_json(self) -> Value {
        match self {
            Num::Int(i) => json!(i),
            Num::Float(x) => match serde_json::Number::from_f64(x) {
                Some(number) => Value::Number(number),
                None => Value::Null,
            },
        }
    }
}

fn as_num(value: &Value) -> Option<Num> {
    match value {
        Value::Number(number) => match number.as_i64() {
            Some(i) => Some(Num::Int(i)),
            None => number.as_f64().map(Num::Float),
        },
        _ => None,
    }
}

struct Acc {
    count: u64,
    numeric: u64,
    sum: Num,
    min: Option<Value>,
    max: Option<Value>,
}

impl Acc {
    fn new() -> Self {
        Acc { count: 0, numeric: 0, sum: Num::Int(0), min: None, max: None }
    }
    fn add_document(&mut self) {
        self.count += 1;
    }
    fn add_value(&mut self, value: &Value) {
        if value.is_null() {
            return;
        }
        self.count += 1;
        if let Some(number) = as_num(value) {
            self.numeric += 1;
            self.sum = self.sum.add(number);
        }
        let replace_min = match &self.min {
            Some(current) => total_cmp(Some(value), Some(current)) == Ordering::Less,
            None => true,
        };
        if replace_min {
            self.min = Some(value.clone());
        }
        let replace_max = match &self.max {
            Some(current) => total_cmp(Some(value), Some(current)) == Ordering::Greater,
            None => true,
        };
        if replace_max {
            self.max = Some(value.clone());
        }
    }
    fn finish(&self, func: AggFn) -> Value {
        match func {
            AggFn::Count => json!(self.count),
            AggFn::Sum => self.sum.to_json(),
            AggFn::Avg => {
                if self.numeric == 0 {
                    Value::Null
                } else {
                    match serde_json::Number::from_f64(self.sum.as_f64() / self.numeric as f64) {
                        Some(number) => Value::Number(number),
                        None => Value::Null,
                    }
                }
            }
            AggFn::Min => self.min.clone().unwrap_or(Value::Null),
            AggFn::Max => self.max.clone().unwrap_or(Value::Null),
        }
    }
}

struct Group {
    key: Vec<Option<Value>>,
    accs: Vec<Acc>,
}

/// Streaming aggregation: feed documents one at a time with [`Aggregator::add`], then [`Aggregator::finish`].
/// Memory is O(groups), not O(documents).
pub struct Aggregator<'a> {
    predicates: &'a [Predicate],
    group_by: &'a [GroupField],
    specs: &'a [AggSpec],
    groups: Vec<Group>,
    index: HashMap<String, usize>,
}

impl<'a> Aggregator<'a> {
    pub fn new(predicates: &'a [Predicate], group_by: &'a [GroupField], specs: &'a [AggSpec]) -> Self {
        let mut groups: Vec<Group> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        if group_by.is_empty() {
            groups.push(Group { key: Vec::new(), accs: specs.iter().map(|_| Acc::new()).collect() });
            // the key of an empty group-by list as computed in `add` (JSON of an empty vector)
            index.insert(serde_json::to_string(&Vec::<Option<Value>>::new()).unwrap_or_default(), 0);
        }
        Self { predicates, group_by, specs, groups, index }
    }

    pub fn add(&mut self, doc: &Doc) {
        if !matches_all(self.predicates, &doc.value) {
            return;
        }
        let key: Vec<Option<Value>> = self.group_by.iter().map(|g| get_path(&doc.value, &g.path).cloned()).collect();
        let key_text = serde_json::to_string(&key).unwrap_or_default();
        let position = match self.index.get(&key_text) {
            Some(position) => *position,
            None => {
                self.groups.push(Group { key: key.clone(), accs: self.specs.iter().map(|_| Acc::new()).collect() });
                self.index.insert(key_text, self.groups.len() - 1);
                self.groups.len() - 1
            }
        };
        let group = &mut self.groups[position];
        for (spec, acc) in self.specs.iter().zip(group.accs.iter_mut()) {
            match &spec.path {
                None => acc.add_document(),
                Some(path) => {
                    if let Some(value) = get_path(&doc.value, path) {
                        acc.add_value(value);
                    }
                }
            }
        }
    }

    pub fn finish(mut self) -> Vec<Value> {
        self.groups.sort_by(|a, b| {
            for (x, y) in a.key.iter().zip(b.key.iter()) {
                let ordering = total_cmp(x.as_ref(), y.as_ref());
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
            Ordering::Equal
        });
        let (group_by, specs) = (self.group_by, self.specs);
        self.groups
            .iter()
            .map(|group| {
                let mut group_object = serde_json::Map::new();
                for (field, value) in group_by.iter().zip(group.key.iter()) {
                    group_object.insert(field.name.clone(), value.clone().unwrap_or(Value::Null));
                }
                let mut values = serde_json::Map::new();
                for (spec, acc) in specs.iter().zip(group.accs.iter()) {
                    values.insert(spec.name.clone(), acc.finish(spec.func));
                }
                json!({"group": Value::Object(group_object), "values": Value::Object(values)})
            })
            .collect()
    }
}

/// Reference (batch) implementation, kept for tests: the server uses the streaming `Aggregator`.
/// Groups matching documents and computes aggregates.
///
/// Returns one JSON object per group: `{"group": {<field>: <value or null>}, "values": {<name>: <result>}}`,
/// ordered by group key. Without `group_by` a single group with an empty `group` object is returned
/// (even when no document matches, so `count` is 0 and `sum` is 0).
#[cfg(test)]
pub fn aggregate(predicates: &[Predicate], docs: &[Doc], group_by: &[GroupField], specs: &[AggSpec]) -> Vec<Value> {
    let mut aggregator = Aggregator::new(predicates, group_by, specs);
    for doc in docs {
        aggregator.add(doc);
    }
    aggregator.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Vec<Doc> {
        vec![
            Doc { id: "don:001".into(), value: json!({"membre": "Awa", "montant": 100, "type": "dime", "tags": ["a", "b"], "adresse": {"ville": "Lomé"}}) },
            Doc { id: "don:002".into(), value: json!({"membre": "Kofi", "montant": 250.5, "type": "offrande", "tags": ["b"]}) },
            Doc { id: "don:003".into(), value: json!({"membre": "Awa", "montant": 50, "type": "dime", "adresse": {"ville": "Kara"}}) },
            Doc { id: "don:004".into(), value: json!({"membre": "Ama", "type": "dime"}) },
            Doc { id: "membre:001".into(), value: json!({"nom": "Awa"}) },
        ]
    }

    fn spec(payload: Value) -> QuerySpec {
        QuerySpec::from_payload(&payload).unwrap()
    }

    fn ids(page: &[Doc]) -> Vec<&str> {
        page.iter().map(|d| d.id.as_str()).collect()
    }

    #[test]
    fn path_lookup_supports_objects_and_array_indexes() {
        let value = json!({"a": {"b": [10, 20]}});
        assert_eq!(get_path(&value, &parse_path("a.b.1").unwrap()), Some(&json!(20)));
        assert_eq!(get_path(&value, &parse_path("a.c").unwrap()), None);
        assert!(parse_path("a..b").is_err());
        assert!(parse_path("").is_err());
    }

    #[test]
    fn comparison_operators_handle_numbers_strings_and_missing_fields() {
        let (total, page) = run_query(&spec(json!({"where": [{"field": "montant", "op": "gte", "value": 100}]})), docs());
        assert_eq!(total, 2);
        assert_eq!(ids(&page), vec!["don:001", "don:002"]);
        let (total, _) = run_query(&spec(json!({"where": [{"field": "montant", "op": "lt", "value": 100}]})), docs());
        assert_eq!(total, 1); // document without montant never matches lt
        let (total, _) = run_query(&spec(json!({"where": [{"field": "montant", "op": "ne", "value": 100}]})), docs());
        assert_eq!(total, 4); // missing field counts as not equal
        let (total, _) = run_query(&spec(json!({"where": [{"field": "montant", "op": "eq", "value": 100.0}]})), docs());
        assert_eq!(total, 1); // 100 == 100.0
        let (total, _) = run_query(&spec(json!({"where": [{"field": "montant", "op": "gt", "value": "texte"}]})), docs());
        assert_eq!(total, 0); // incomparable types
    }

    #[test]
    fn in_contains_prefix_and_exists() {
        let q = |p: Value| run_query(&spec(json!({"where": [p]})), docs()).0;
        assert_eq!(q(json!({"field": "type", "op": "in", "value": ["dime", "offrande"]})), 4);
        assert_eq!(q(json!({"field": "membre", "op": "contains", "value": "aW"})), 2);
        assert_eq!(q(json!({"field": "tags", "op": "contains", "value": "b"})), 2);
        assert_eq!(q(json!({"field": "membre", "op": "prefix", "value": "A"})), 3);
        assert_eq!(q(json!({"field": "adresse.ville", "op": "exists"})), 2);
        assert_eq!(q(json!({"field": "adresse.ville", "op": "exists", "value": false})), 3);
    }

    #[test]
    fn invalid_predicates_are_rejected() {
        assert!(parse_predicates(Some(&json!("x"))).is_err());
        assert!(parse_predicates(Some(&json!([{"field": "a"}]))).is_err());
        assert!(parse_predicates(Some(&json!([{"field": "a", "op": "regex", "value": "x"}]))).is_err());
        assert!(parse_predicates(Some(&json!([{"field": "a", "op": "in", "value": 1}]))).is_err());
        assert!(parse_predicates(Some(&json!([{"field": "a", "op": "eq"}]))).is_err());
        assert!(QuerySpec::from_payload(&json!({"limit": 0})).is_err());
        assert!(QuerySpec::from_payload(&json!({"limit": 5000})).is_err());
        assert!(QuerySpec::from_payload(&json!({"offset": -1})).is_err());
    }

    #[test]
    fn sorting_is_total_and_missing_values_sort_last() {
        let (_, page) = run_query(&spec(json!({"order_by": [{"field": "montant"}], "where": [{"field": "type", "op": "eq", "value": "dime"}]})), docs());
        assert_eq!(ids(&page), vec!["don:003", "don:001", "don:004"]);
        let (_, page) = run_query(&spec(json!({"order_by": {"field": "montant", "desc": true}, "where": [{"field": "type", "op": "eq", "value": "dime"}]})), docs());
        assert_eq!(ids(&page), vec!["don:004", "don:001", "don:003"]);
        // ties are broken by id
        let (_, page) = run_query(&spec(json!({"order_by": [{"field": "type"}]})), docs());
        assert_eq!(ids(&page), vec!["don:001", "don:003", "don:004", "don:002", "membre:001"]);
    }

    #[test]
    fn pagination_reports_total_before_paging() {
        let (total, page) = run_query(&spec(json!({"limit": 2, "offset": 1})), docs());
        assert_eq!(total, 5);
        assert_eq!(ids(&page), vec!["don:002", "don:003"]);
        let (total, page) = run_query(&spec(json!({"limit": 2, "offset": 10})), docs());
        assert_eq!((total, page.len()), (5, 0));
    }

    #[test]
    fn count_applies_predicates() {
        let preds = parse_predicates(Some(&json!([{"field": "type", "op": "eq", "value": "dime"}]))).unwrap();
        assert_eq!(count(&preds, &docs()), 3);
        assert_eq!(count(&[], &docs()), 5);
    }

    #[test]
    fn aggregate_without_group_returns_one_group_even_when_empty() {
        let specs = parse_aggregates(Some(&json!([
            {"fn": "count"}, {"fn": "sum", "field": "montant", "as": "total"}, {"fn": "avg", "field": "montant"},
            {"fn": "min", "field": "montant"}, {"fn": "max", "field": "montant"}, {"fn": "count", "field": "montant", "as": "avec_montant"}
        ]))).unwrap();
        let preds = parse_predicates(Some(&json!([{"field": "type", "op": "eq", "value": "dime"}]))).unwrap();
        let result = aggregate(&preds, &docs(), &[], &specs);
        assert_eq!(result.len(), 1);
        let values = &result[0]["values"];
        assert_eq!(result[0]["group"], json!({}));
        assert_eq!(values["count"], 3);
        assert_eq!(values["total"], 150); // integer sums stay integers
        assert_eq!(values["avg_montant"], 75.0);
        assert_eq!(values["min_montant"], 50);
        assert_eq!(values["max_montant"], 100);
        assert_eq!(values["avec_montant"], 2);
        let none = parse_predicates(Some(&json!([{"field": "type", "op": "eq", "value": "inconnu"}]))).unwrap();
        let empty = aggregate(&none, &docs(), &[], &specs);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0]["values"]["count"], 0);
        assert_eq!(empty[0]["values"]["total"], 0);
        assert_eq!(empty[0]["values"]["avg_montant"], Value::Null);
        assert_eq!(empty[0]["values"]["min_montant"], Value::Null);
    }

    #[test]
    fn aggregate_groups_are_sorted_and_mixed_numbers_promote_to_float() {
        let specs = parse_aggregates(Some(&json!([{"fn": "sum", "field": "montant", "as": "total"}, {"fn": "count"}]))).unwrap();
        let groups = parse_group_by(Some(&json!("type"))).unwrap();
        let preds = parse_predicates(Some(&json!([{"field": "montant", "op": "exists"}]))).unwrap();
        let result = aggregate(&preds, &docs(), &groups, &specs);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0]["group"], json!({"type": "dime"}));
        assert_eq!(result[0]["values"]["total"], 150);
        assert_eq!(result[0]["values"]["count"], 2);
        assert_eq!(result[1]["group"], json!({"type": "offrande"}));
        assert_eq!(result[1]["values"]["total"], 250.5);
        // group by a field that is missing on some documents: missing becomes null and sorts last
        let by_city = parse_group_by(Some(&json!(["adresse.ville"]))).unwrap();
        let result = aggregate(&[], &docs(), &by_city, &parse_aggregates(None).unwrap());
        let keys: Vec<Value> = result.iter().map(|g| g["group"]["adresse.ville"].clone()).collect();
        assert_eq!(keys, vec![json!("Kara"), json!("Lomé"), Value::Null]);
        assert_eq!(result[2]["values"]["count"], 3);
    }

    #[test]
    fn streaming_collector_and_aggregator_match_the_batch_functions() {
        let all = docs();
        for payload in [
            json!({"order_by": [{"field": "montant", "desc": true}, {"field": "type"}], "limit": 3, "offset": 1}),
            json!({"order_by": {"field": "type"}, "where": [{"field": "type", "op": "eq", "value": "dime"}]}),
            json!({"limit": 2}),
        ] {
            let query = spec(payload);
            let (batch_total, batch_page) = run_query(&query, all.clone());
            let mut collector = QueryCollector::new(&query);
            for doc in &all { collector.add(doc); }
            let (total, page_ids) = collector.finish();
            assert_eq!(total, batch_total);
            assert_eq!(page_ids, ids(&batch_page).iter().map(|s| s.to_string()).collect::<Vec<_>>());
        }
        let specs = parse_aggregates(Some(&json!([{"fn": "sum", "field": "montant", "as": "total"}, {"fn": "count"}]))).unwrap();
        let groups = parse_group_by(Some(&json!("type"))).unwrap();
        let mut aggregator = Aggregator::new(&[], &groups, &specs);
        for doc in &all { aggregator.add(doc); }
        assert_eq!(aggregator.finish(), aggregate(&[], &all, &groups, &specs));
    }

    #[test]
    fn aggregate_specs_are_validated() {
        assert!(parse_aggregates(Some(&json!([{"fn": "sum"}]))).is_err());
        assert!(parse_aggregates(Some(&json!([{"fn": "median", "field": "x"}]))).is_err());
        assert!(parse_aggregates(Some(&json!([{"fn": "count"}, {"fn": "count"}]))).is_err());
        assert!(parse_group_by(Some(&json!(["a", "b", "c", "d", "e"]))).is_err());
        assert!(parse_group_by(Some(&json!(5))).is_err());
    }
}
