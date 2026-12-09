use crate::{parse_query, IqlQuery, QueryError};
use idb_core::Query as NativeQuery;
use thiserror::Error;
use std::path::Path;

/// A successfully parsed IQL statement and its native IDB query representation.
#[derive(Debug, Clone)]
pub struct CompiledQuery {
    pub source: String,
    pub logical: IqlQuery,
    pub native: NativeQuery,
}

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("IQL parse error: {0}")]
    Parse(#[from] QueryError),
    #[error("IQL-to-IDB compilation error: {0}")]
    Lowering(String),
    #[error("IQL source file must use the .iql extension: {0}")]
    InvalidFileExtension(String),
    #[error("cannot read IQL source file: {0}")]
    Io(#[from] std::io::Error),
}

/// IQL Core compiler front-end. Parsing and lowering are deterministic and
/// provider-independent; unsupported constructs fail explicitly.
pub struct IqlCompiler;

impl IqlCompiler {
    /// Compile IQL source text held in memory.
    pub fn compile(source: &str) -> Result<CompiledQuery, CompileError> {
        let logical = parse_query(source)?;
        let native = logical
            .to_idb_query()
            .map_err(|error| CompileError::Lowering(error.to_string()))?;
        Ok(CompiledQuery {
            source: source.to_string(),
            logical,
            native,
        })
    }

    /// Read and compile a native `.iql` source file. The extension is checked
    /// before reading so `.idb` database files cannot be mistaken for code.
    pub fn compile_file(path: impl AsRef<Path>) -> Result<CompiledQuery, CompileError> {
        let path = path.as_ref();
        let is_iql = path.extension().and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("iql")).unwrap_or(false);
        if !is_iql {
            return Err(CompileError::InvalidFileExtension(path.display().to_string()));
        }
        let source = std::fs::read_to_string(path)?;
        Self::compile(&source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_iql_to_native_query() {
        let compiled = IqlCompiler::compile(
            "FIND INTENTS\nWHERE DOMAIN = 'pharmacy' AND PRIORITY >= 80\nLIMIT 20",
        ).unwrap();
        assert_eq!(compiled.logical.limit, 20);
        assert!(compiled.native.expression.is_some());
    }

    #[test]
    fn compile_file_requires_iql_extension() {
        let error = IqlCompiler::compile_file("ecole_db.idb").unwrap_err();
        assert!(error.to_string().contains(".iql"));
    }

    #[test]
    fn compiles_native_iql_file() {
        let path = std::env::temp_dir().join(format!("iql-query-{}.iql", std::process::id()));
        std::fs::write(&path, "FIND INTENTS\nWHERE DOMAIN = 'ecole'\nLIMIT 5").unwrap();
        let compiled = IqlCompiler::compile_file(&path).unwrap();
        assert_eq!(compiled.logical.limit, 5);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_unsupported_graph_lowering_instead_of_ignoring_it() {
        let error = IqlCompiler::compile(
            "FIND INTENTS\nFOLLOW RELATION DEPENDS_ON DEPTH 2",
        ).unwrap_err();
        assert!(error.to_string().contains("graph traversal"));
    }
}
