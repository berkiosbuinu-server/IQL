//! Native IDB query model and deterministic query planning.
//!
//! Queries operate on IDB secondary-index metadata and document identifiers.
//! Payloads remain opaque and are never parsed by the database engine.

use std::fmt;

/// One index predicate. String comparisons use UTF-8 bytewise lexicographic order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    Eq { index: String, value: String },
    NotEq { index: String, value: String },
    In { index: String, values: Vec<String> },
    Prefix { index: String, prefix: String },
    Exists { index: String },
    Gt { index: String, value: String },
    Gte { index: String, value: String },
    Lt { index: String, value: String },
    Lte { index: String, value: String },
}

impl Predicate {
    pub fn eq(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Eq { index: index.into(), value: value.into() }
    }
    pub fn not_eq(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::NotEq { index: index.into(), value: value.into() }
    }
    pub fn one_of<I, S>(index: impl Into<String>, values: I) -> Self
    where I: IntoIterator<Item = S>, S: Into<String> {
        Self::In { index: index.into(), values: values.into_iter().map(Into::into).collect() }
    }
    pub fn prefix(index: impl Into<String>, prefix: impl Into<String>) -> Self {
        Self::Prefix { index: index.into(), prefix: prefix.into() }
    }
    pub fn exists(index: impl Into<String>) -> Self { Self::Exists { index: index.into() } }
    pub fn gt(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Gt { index: index.into(), value: value.into() }
    }
    pub fn gte(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Gte { index: index.into(), value: value.into() }
    }
    pub fn lt(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Lt { index: index.into(), value: value.into() }
    }
    pub fn lte(index: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Lte { index: index.into(), value: value.into() }
    }

    pub(crate) fn index_name(&self) -> &str {
        match self {
            Self::Eq { index, .. } | Self::NotEq { index, .. } | Self::In { index, .. }
            | Self::Prefix { index, .. } | Self::Exists { index } | Self::Gt { index, .. }
            | Self::Gte { index, .. } | Self::Lt { index, .. } | Self::Lte { index, .. } => index,
        }
    }
}

/// Sort direction for deterministic query results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection { Asc, Desc }

/// Supported sort keys. Index sorting uses the smallest indexed value per document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SortBy { Id, IndexValue(String) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub by: SortBy,
    pub direction: SortDirection,
}

/// Boolean expression tree for native IDB queries. Empty AND matches all documents;
/// empty OR matches none. NOT is evaluated against the complete document universe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Predicate(Predicate),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
}

impl Expr {
    pub fn atom(predicate: Predicate) -> Self { Self::Predicate(predicate) }
    pub fn and(expressions: impl IntoIterator<Item = Expr>) -> Self { Self::And(expressions.into_iter().collect()) }
    pub fn or(expressions: impl IntoIterator<Item = Expr>) -> Self { Self::Or(expressions.into_iter().collect()) }
    pub fn not(expression: Expr) -> Self { Self::Not(Box::new(expression)) }
}

/// Explainable tree describing candidate-set evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanNode {
    FullScan { estimated_documents: usize },
    IndexLookup { index: String, estimated_documents: usize },
    Intersect { children: Vec<PlanNode>, estimated_documents: usize },
    Union { children: Vec<PlanNode>, estimated_documents: usize },
    Complement { child: Box<PlanNode>, estimated_documents: usize },
}

/// A query combines legacy predicates with AND semantics, optionally extended
/// by a boolean expression tree, then sorts and paginates.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Query {
    pub predicates: Vec<Predicate>,
    pub expression: Option<Expr>,
    pub sort: Option<SortSpec>,
    pub offset: usize,
    pub limit: Option<usize>,
}

impl Query {
    pub fn new() -> Self { Self::default() }
    pub fn filter(mut self, predicate: Predicate) -> Self {
        self.predicates.push(predicate);
        self
    }
    pub fn where_expr(mut self, expression: Expr) -> Self { self.expression = Some(expression); self }
    pub fn sort_by(mut self, by: SortBy, direction: SortDirection) -> Self {
        self.sort = Some(SortSpec { by, direction });
        self
    }
    pub fn offset(mut self, offset: usize) -> Self { self.offset = offset; self }
    pub fn limit(mut self, limit: usize) -> Self { self.limit = Some(limit); self }
}

/// Query execution plan and observed execution counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPlan {
    pub strategy: String,
    pub tree: PlanNode,
    pub estimated_candidates: usize,
    pub used_indexes: Vec<String>,
    pub candidate_documents: usize,
    pub matched_documents: usize,
    pub returned_documents: usize,
    pub offset: usize,
    pub limit: Option<usize>,
    pub sort: Option<SortSpec>,
}

/// Query result with its execution plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryResult {
    pub documents: Vec<super::Document>,
    pub plan: QueryPlan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError(pub String);

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "IDB query error: {}", self.0) }
}
impl std::error::Error for QueryError {}
