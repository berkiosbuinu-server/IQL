use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Scalar { Null(Option<()>), Bool(bool), Number(f64), Text(String), Parameter { name: String } }
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Operator { Eq, NotEq, Gt, Gte, Lt, Lte, Contains, In }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Predicate { pub field: String, pub operator: Operator, pub values: Vec<Scalar> }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Expr { Predicate(Predicate), And(Vec<Expr>), Or(Vec<Expr>), Not(Box<Expr>) }
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IqlQuery {
    pub expression: Option<Expr>,
    pub follow_relation: Option<String>,
    pub depth: u8,
    pub order_by: Option<String>,
    pub descending: bool,
    pub limit: usize,
}
#[derive(Debug, Error)]
pub enum QueryError {
    #[error("query is empty")] Empty,
    #[error("query must begin with FIND INTENTS")] Header,
    #[error("unsupported or malformed clause: {0}")] Clause(String),
    #[error("invalid expression: {0}")] Expression(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Token { Word(String), Value(Scalar), Parameter(String), LParen, RParen, Comma, Op(Operator), End }

struct Lexer<'a> { src: &'a str, pos: usize }
impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self { Self { src, pos: 0 } }
    fn next(&mut self) -> Result<Token, QueryError> {
        let b = self.src.as_bytes();
        while self.pos < b.len() && b[self.pos].is_ascii_whitespace() { self.pos += 1; }
        if self.pos >= b.len() { return Ok(Token::End); }
        let c = b[self.pos];
        if c == b'(' { self.pos += 1; return Ok(Token::LParen); }
        if c == b')' { self.pos += 1; return Ok(Token::RParen); }
        if c == b',' { self.pos += 1; return Ok(Token::Comma); }
        if c == b'$' {
            self.pos += 1;
            let start = self.pos;
            while self.pos < b.len() && (b[self.pos].is_ascii_alphanumeric() || b[self.pos] == b'_') { self.pos += 1; }
            if self.pos == start { return Err(QueryError::Expression("parameter must use $name syntax".into())); }
            let name = &self.src[start..self.pos];
            if !name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes()[0] != b'_' {
                return Err(QueryError::Expression("parameter name must start with a letter or underscore".into()));
            }
            return Ok(Token::Parameter(name.to_string()));
        }
        if c == b'\'' || c == b'"' {
            let quote = c; self.pos += 1; let mut out = String::new();
            while self.pos < b.len() {
                let ch = self.src[self.pos..].chars().next().unwrap();
                self.pos += ch.len_utf8();
                if ch as u32 == quote as u32 { return Ok(Token::Value(Scalar::Text(out))); }
                if ch == '\\' {
                    if self.pos >= b.len() { break; }
                    let esc = self.src[self.pos..].chars().next().unwrap(); self.pos += esc.len_utf8();
                    out.push(match esc { 'n' => '\n', 'r' => '\r', 't' => '\t', x => x });
                } else { out.push(ch); }
            }
            return Err(QueryError::Expression("unterminated quoted string".into()));
        }
        for (s, op) in [(">=",Operator::Gte),("<=",Operator::Lte),("!=",Operator::NotEq),("=",Operator::Eq),(">",Operator::Gt),("<",Operator::Lt)] {
            if self.src[self.pos..].starts_with(s) { self.pos += s.len(); return Ok(Token::Op(op)); }
        }
        let start = self.pos;
        while self.pos < b.len() && !b[self.pos].is_ascii_whitespace() && !b"(),=<>!".contains(&b[self.pos]) { self.pos += 1; }
        if self.pos == start { return Err(QueryError::Expression(self.src[self.pos..].chars().next().unwrap().to_string())); }
        let word = &self.src[start..self.pos];
        let upper = word.to_ascii_uppercase();
        if upper == "CONTAINS" { return Ok(Token::Op(Operator::Contains)); }
        if upper == "NULL" { return Ok(Token::Value(Scalar::Null(None))); }
        if upper == "TRUE" { return Ok(Token::Value(Scalar::Bool(true))); }
        if upper == "FALSE" { return Ok(Token::Value(Scalar::Bool(false))); }
        if let Ok(n) = word.parse::<f64>() { return Ok(Token::Value(Scalar::Number(n))); }
        Ok(Token::Word(word.to_string()))
    }
}

struct ExprParser { tokens: Vec<Token>, pos: usize }
impl ExprParser {
    fn from_str(s: &str) -> Result<Self, QueryError> {
        let mut lex = Lexer::new(s); let mut tokens = Vec::new();
        loop { let t = lex.next()?; let done = t == Token::End; tokens.push(t); if done { break; } }
        Ok(Self { tokens, pos: 0 })
    }
    fn peek(&self) -> &Token { &self.tokens[self.pos] }
    fn take(&mut self) -> Token { let t=self.tokens[self.pos].clone(); self.pos+=1; t }
    fn keyword(&self, k: &str) -> bool { matches!(self.peek(), Token::Word(w) if w.eq_ignore_ascii_case(k)) }
    fn eat_keyword(&mut self, k: &str) -> bool { if self.keyword(k) { self.take(); true } else { false } }
    fn parse(mut self) -> Result<Expr, QueryError> {
        let e=self.parse_or()?;
        if self.peek()!=&Token::End { return Err(QueryError::Expression(format!("unexpected token {:?}",self.peek()))); }
        Ok(e)
    }
    fn parse_or(&mut self) -> Result<Expr, QueryError> {
        let mut xs=vec![self.parse_and()?];
        while self.eat_keyword("OR") { xs.push(self.parse_and()?); }
        Ok(if xs.len()==1 { xs.remove(0) } else { Expr::Or(xs) })
    }
    fn parse_and(&mut self) -> Result<Expr, QueryError> {
        let mut xs=vec![self.parse_unary()?];
        while self.eat_keyword("AND") { xs.push(self.parse_unary()?); }
        Ok(if xs.len()==1 { xs.remove(0) } else { Expr::And(xs) })
    }
    fn parse_unary(&mut self) -> Result<Expr, QueryError> {
        if self.eat_keyword("NOT") { return Ok(Expr::Not(Box::new(self.parse_unary()?))); }
        if self.peek()==&Token::LParen {
            self.take(); let e=self.parse_or()?;
            if self.take()!=Token::RParen { return Err(QueryError::Expression("missing closing parenthesis".into())); }
            return Ok(e);
        }
        self.parse_predicate()
    }
    fn parse_predicate(&mut self) -> Result<Expr, QueryError> {
        let field=match self.take() { Token::Word(w)=>w.to_ascii_lowercase(), x=>return Err(QueryError::Expression(format!("expected field, got {x:?}"))) };
        let op=if self.eat_keyword("IN") { Operator::In } else {
            match self.take() { Token::Op(op)=>op, x=>return Err(QueryError::Expression(format!("expected comparison operator after {field}, got {x:?}"))) }
        };
        let mut values=Vec::new();
        if op==Operator::In {
            if self.take()!=Token::LParen { return Err(QueryError::Expression("IN requires a parenthesized value list".into())); }
            loop {
                match self.take() {
                    Token::Value(v) => values.push(v),
                    Token::Parameter(name) => values.push(Scalar::Parameter { name }),
                    x => return Err(QueryError::Expression(format!("expected IN value, got {x:?}")))
                }
                match self.take() { Token::Comma=>continue, Token::RParen=>break, x=>return Err(QueryError::Expression(format!("expected comma or closing parenthesis, got {x:?}"))) }
            }
            if values.is_empty() { return Err(QueryError::Expression("IN list cannot be empty".into())); }
        } else {
            match self.take() {
                Token::Value(v) => values.push(v),
                Token::Parameter(name) => values.push(Scalar::Parameter { name }),
                x => return Err(QueryError::Expression(format!("expected comparison value, got {x:?}")))
            }
        }
        Ok(Expr::Predicate(Predicate { field, operator:op, values }))
    }
}

pub fn parse_query(source: &str) -> Result<IqlQuery, QueryError> {
    let lines: Vec<&str> = source.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("--")).collect();
    if lines.is_empty() { return Err(QueryError::Empty); }
    if !lines[0].eq_ignore_ascii_case("FIND INTENTS") && !lines[0].to_ascii_uppercase().starts_with("FIND INTENTS ") { return Err(QueryError::Header); }
    let mut result=IqlQuery { expression:None, follow_relation:None, depth:1, order_by:Some("priority".into()), descending:true, limit:100 };
    let mut where_parts=Vec::new(); let mut clauses=Vec::new();
    if lines[0].len()>"FIND INTENTS".len() { clauses.push(lines[0]["FIND INTENTS".len()..].trim().to_string()); }
    clauses.extend(lines.iter().skip(1).map(|s|(*s).to_string()));
    for owned in &clauses {
        let line=owned.as_str(); let upper=line.to_ascii_uppercase();
        if upper.starts_with("WHERE ") { where_parts.push(line[6..].trim().to_string()); }
        else if upper.starts_with("AND ") || upper.starts_with("OR ") || upper.starts_with("NOT ") || line=="(" || line==")" {
            where_parts.push(line.to_string());
        } else if upper.starts_with("FOLLOW RELATION ") {
            let rest=line[16..].trim(); let mut p=rest.split_whitespace();
            result.follow_relation=Some(p.next().ok_or_else(||QueryError::Clause(line.into()))?.to_ascii_uppercase());
            if let Some(word)=p.next() { if !word.eq_ignore_ascii_case("DEPTH") { return Err(QueryError::Clause(line.into())); } }
            if let Some(depth)=p.next() { result.depth=depth.parse().map_err(|_|QueryError::Clause(line.into()))?; }
            if p.next().is_some() || !(1..=10).contains(&result.depth) { return Err(QueryError::Clause("relation depth must be 1..=10".into())); }
        } else if upper.starts_with("ORDER BY ") {
            let x:Vec<&str>=line[9..].split_whitespace().collect();
            if x.is_empty() || x.len()>2 { return Err(QueryError::Clause(line.into())); }
            result.order_by=Some(x[0].to_ascii_lowercase());
            if x.len()==2 { if x[1].eq_ignore_ascii_case("ASC"){result.descending=false}else if x[1].eq_ignore_ascii_case("DESC"){result.descending=true}else{return Err(QueryError::Clause(line.into()));} }
        } else if upper.starts_with("LIMIT ") {
            result.limit=line[6..].trim().parse().map_err(|_|QueryError::Clause(line.into()))?;
            if !(1..=10_000).contains(&result.limit) { return Err(QueryError::Clause("LIMIT must be 1..=10000".into())); }
        } else { return Err(QueryError::Clause(line.into())); }
    }
    if !where_parts.is_empty() { result.expression=Some(ExprParser::from_str(&where_parts.join(" "))?.parse()?); }
    Ok(result)
}


impl IqlQuery {
    /// Bind typed `$name` placeholders without interpolating query source text.
    /// Missing and unused bindings are rejected.
    pub fn bind_parameters(
        &self,
        parameters: &std::collections::BTreeMap<String, Scalar>,
    ) -> Result<Self, QueryError> {
        fn bind_expr(
            expr: &Expr,
            parameters: &std::collections::BTreeMap<String, Scalar>,
            used: &mut std::collections::BTreeSet<String>,
        ) -> Result<Expr, QueryError> {
            Ok(match expr {
                Expr::Predicate(predicate) => {
                    let mut bound = predicate.clone();
                    for value in &mut bound.values {
                        if let Scalar::Parameter { name } = value {
                            let replacement = parameters.get(name).ok_or_else(|| QueryError::Expression(format!("missing parameter ${name}")))?;
                            if matches!(replacement, Scalar::Parameter { .. }) {
                                return Err(QueryError::Expression(format!("parameter ${name} cannot bind to another parameter")));
                            }
                            used.insert(name.clone());
                            *value = replacement.clone();
                        }
                    }
                    Expr::Predicate(bound)
                }
                Expr::And(items) => Expr::And(items.iter().map(|item| bind_expr(item, parameters, used)).collect::<Result<_,_>>()?),
                Expr::Or(items) => Expr::Or(items.iter().map(|item| bind_expr(item, parameters, used)).collect::<Result<_,_>>()?),
                Expr::Not(item) => Expr::Not(Box::new(bind_expr(item, parameters, used)?)),
            })
        }
        let mut used = std::collections::BTreeSet::new();
        let mut bound = self.clone();
        if let Some(expression) = &self.expression {
            bound.expression = Some(bind_expr(expression, parameters, &mut used)?);
        }
        if let Some(unused) = parameters.keys().find(|name| !used.contains(*name)) {
            return Err(QueryError::Expression(format!("unused parameter ${unused}")));
        }
        Ok(bound)
    }

    /// Translate the supported indexed subset into an IDB-native query.
    /// Graph traversal and substring search are rejected rather than approximated.
    pub fn to_idb_query(&self) -> Result<idb_core::Query, QueryError> {
        use idb_core::{Expr as NativeExpr, Predicate as NativePredicate, Query as NativeQuery, SortBy, SortDirection};
        fn scalar_text(value: &Scalar) -> String {
            match value {
                Scalar::Null(_) => "null".into(),
                Scalar::Bool(v) => v.to_string(),
                Scalar::Number(v) => v.to_string(),
                Scalar::Text(v) => v.clone(),
                Scalar::Parameter { name } => format!("${name}"),
            }
        }
        fn convert(expr: &Expr) -> Result<NativeExpr, QueryError> {
            let predicate = |p: &Predicate| -> Result<NativePredicate, QueryError> {
                let first = p.values.first().ok_or_else(|| QueryError::Expression("predicate has no value".into()))?;
                if let Some(Scalar::Parameter { name }) = p.values.iter().find(|value| matches!(value, Scalar::Parameter { .. })) {
                    return Err(QueryError::Expression(format!("unbound parameter ${name}")));
                }
                let value = if p.field.eq_ignore_ascii_case("priority") {
                    match first {
                        Scalar::Number(n) if n.is_finite() && *n >= 0.0 && *n <= 100.0 => format!("{:03}", *n as u8),
                        _ => scalar_text(first),
                    }
                } else { scalar_text(first) };
                Ok(match p.operator {
                    Operator::Eq => NativePredicate::eq(p.field.clone(), value),
                    Operator::NotEq => NativePredicate::not_eq(p.field.clone(), value),
                    Operator::Gt => NativePredicate::gt(p.field.clone(), value),
                    Operator::Gte => NativePredicate::gte(p.field.clone(), value),
                    Operator::Lt => NativePredicate::lt(p.field.clone(), value),
                    Operator::Lte => NativePredicate::lte(p.field.clone(), value),
                    Operator::In => NativePredicate::one_of(p.field.clone(), p.values.iter().map(|v| {
                        if p.field.eq_ignore_ascii_case("priority") {
                            match v { Scalar::Number(n) if n.is_finite() && *n >= 0.0 && *n <= 100.0 => format!("{:03}", *n as u8), _ => scalar_text(v) }
                        } else { scalar_text(v) }
                    })),
                    Operator::Contains => return Err(QueryError::Expression("CONTAINS requires the future native text-index engine".into())),
                })
            };
            Ok(match expr {
                Expr::Predicate(p) => NativeExpr::atom(predicate(p)?),
                Expr::And(xs) => NativeExpr::and(xs.iter().map(convert).collect::<Result<Vec<_>,_>>()?),
                Expr::Or(xs) => NativeExpr::or(xs.iter().map(convert).collect::<Result<Vec<_>,_>>()?),
                Expr::Not(x) => NativeExpr::not(convert(x)?),
            })
        }
        if self.follow_relation.is_some() {
            return Err(QueryError::Expression("FOLLOW RELATION requires the graph traversal engine".into()));
        }
        let mut query = NativeQuery::new().limit(self.limit);
        if let Some(expr) = &self.expression { query = query.where_expr(convert(expr)?); }
        if let Some(field) = &self.order_by {
            query = query.sort_by(SortBy::IndexValue(field.clone()), if self.descending { SortDirection::Desc } else { SortDirection::Asc });
        }
        Ok(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn precedence_and_parentheses() {
        let q=parse_query("FIND INTENTS\nWHERE DOMAIN = 'pharmacy' AND (PRIORITY >= 80 OR STATUS = 'urgent')\nLIMIT 20").unwrap();
        assert_eq!(q.limit,20);
        assert!(matches!(q.expression,Some(Expr::And(_))));
    }
    #[test] fn not_and_in() {
        let q=parse_query("FIND INTENTS\nWHERE NOT STATUS IN ('done', 'cancelled')").unwrap();
        assert!(matches!(q.expression,Some(Expr::Not(_))));
    }
    #[test] fn translates_query_to_native_idb() {
        let q=parse_query("FIND INTENTS\nWHERE DOMAIN = 'pharmacy' AND PRIORITY >= 80\nLIMIT 20").unwrap();
        assert!(q.to_idb_query().is_ok());
    }
    #[test] fn translates_priority_numeric_index_format() {
        let q=parse_query("FIND INTENTS\nWHERE PRIORITY IN (80, 90)").unwrap();
        let native=q.to_idb_query().unwrap();
        assert!(native.expression.is_some());
    }


    #[test]
    fn binds_typed_query_parameters_before_native_lowering() {
        let query = parse_query("FIND INTENTS\nWHERE DOMAIN = $domain AND PRIORITY >= $minimum\nLIMIT 50").unwrap();
        let parameters = std::collections::BTreeMap::from([
            ("domain".into(), Scalar::Text("pharmacy".into())),
            ("minimum".into(), Scalar::Number(80.0)),
        ]);
        let bound = query.bind_parameters(&parameters).unwrap();
        assert!(bound.to_idb_query().is_ok());
    }

    #[test]
    fn rejects_missing_and_unused_query_parameters() {
        let query = parse_query("FIND INTENTS\nWHERE DOMAIN = $domain").unwrap();
        assert!(query.bind_parameters(&std::collections::BTreeMap::new()).is_err());
        let parameters = std::collections::BTreeMap::from([
            ("domain".into(), Scalar::Text("pharmacy".into())),
            ("unused".into(), Scalar::Text("x".into())),
        ]);
        assert!(query.bind_parameters(&parameters).is_err());
        assert!(query.to_idb_query().is_err());
    }
    #[test] fn quoted_keyword_is_not_split() {
        let q=parse_query("FIND INTENTS\nWHERE TARGET = 'sales AND stock'").unwrap();
        assert!(q.expression.is_some());
    }
}
