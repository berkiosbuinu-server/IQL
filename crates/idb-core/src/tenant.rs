//! Tenant-safe document identifiers for multi-tenant IDB deployments.
//!
//! This module provides namespace construction and validation primitives. A
//! server must obtain the tenant from authenticated identity, never from an
//! untrusted request field, and must use `TenantScope` for every document key.
use std::fmt;

const PREFIX: &str = "t1:";

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TenantId(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantError(pub String);

impl fmt::Display for TenantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) }
}
impl std::error::Error for TenantError {}

impl TenantId {
    /// Tenant identifiers are deliberately restricted to URL/log-safe ASCII.
    pub fn new(value: impl Into<String>) -> Result<Self, TenantError> {
        let value = value.into();
        if value.is_empty() || value.len() > 64
            || !value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
            return Err(TenantError("tenant id must contain 1-64 lowercase ASCII letters, digits, '-' or '_'".into()));
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str { &self.0 }
}

/// A tenant-bound namespace. Construct this only after authenticating the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantScope { tenant: TenantId }

impl TenantScope {
    pub fn new(tenant: TenantId) -> Self { Self { tenant } }
    pub fn tenant(&self) -> &TenantId { &self.tenant }

    /// Encodes an application document ID into a collision-free tenant key.
    pub fn document_key(&self, document_id: &str) -> Result<String, TenantError> {
        if document_id.is_empty() || document_id.len() > 1024 || document_id.as_bytes().contains(&0) {
            return Err(TenantError("document id must contain 1-1024 bytes and no NUL".into()));
        }
        Ok(format!("{PREFIX}{}:{}:{}", self.tenant.0.len(), self.tenant.0, document_id))
    }

    /// Returns the application ID only when the stored key belongs to this tenant.
    pub fn resolve_document_key<'a>(&self, key: &'a str) -> Result<&'a str, TenantError> {
        let rest = key.strip_prefix(PREFIX).ok_or_else(|| TenantError("invalid tenant key version".into()))?;
        let (len_text, rest) = rest.split_once(':').ok_or_else(|| TenantError("malformed tenant key".into()))?;
        let len: usize = len_text.parse().map_err(|_| TenantError("malformed tenant length".into()))?;
        let (tenant, document_id) = rest.split_once(':').ok_or_else(|| TenantError("malformed tenant key".into()))?;
        if tenant.len() != len || tenant != self.tenant.0 {
            return Err(TenantError("tenant namespace mismatch".into()));
        }
        if document_id.is_empty() { return Err(TenantError("empty document id".into())); }
        Ok(document_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tenant_keys_are_isolated_and_round_trip() {
        let a = TenantScope::new(TenantId::new("company_a").unwrap());
        let b = TenantScope::new(TenantId::new("company_b").unwrap());
        let key = a.document_key("invoice:2026:001").unwrap();
        assert_eq!(a.resolve_document_key(&key).unwrap(), "invoice:2026:001");
        assert!(b.resolve_document_key(&key).is_err());
    }
    #[test]
    fn tenant_ids_are_validated() {
        assert!(TenantId::new("Company A").is_err());
        assert!(TenantId::new("x".repeat(65)).is_err());
        assert!(TenantId::new("company-42").is_ok());
    }
}
