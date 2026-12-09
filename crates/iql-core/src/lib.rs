//! IQL Core: typed intent model, strict IQL parser and native IDB access facade.
//! This first Rust milestone establishes the compatibility-oriented foundation.

mod compiler;
mod model;
mod parser;
mod store;

pub use compiler::{CompileError, CompiledQuery, IqlCompiler};
pub use model::{Evidence, Intent, IntentRelation, RelationType};
pub use parser::{parse_query, Expr, IqlQuery, Operator, Predicate, QueryError, Scalar};
pub use store::{IqlDatabase, IqlStoreError};

pub use idb_core::QueryPlan as IqlExecutionPlan;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
