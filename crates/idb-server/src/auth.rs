//! Token scopes and the named, revocable API-token registry (parity with Python `iql/tokens.py`).
//!
//! * Tokens declared in the server manifest keep working and have the `admin` scope.
//! * Registry tokens are created with `token.create` (admin only). Only the SHA-256 digest is stored,
//!   inside the tenant's own database under `_sys:token:<name>`; the secret is returned once.
//! * The registry is cached in memory (digest -> record): authentication never scans the database,
//!   and revocation/expiry take effect on the next request.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub const TOKEN_PREFIX: &str = "_sys:token:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Read,
    Write,
    Admin,
}

impl Scope {
    pub fn parse(text: &str) -> Option<Scope> {
        match text {
            "read" => Some(Scope::Read),
            "write" => Some(Scope::Write),
            "admin" => Some(Scope::Admin),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
            Scope::Admin => "admin",
        }
    }
    /// `write` includes `read`; `admin` includes everything.
    pub fn allows(self, required: Scope) -> bool {
        self >= required
    }
}

/// Scope required by each operation; `None` means the operation does not exist.
pub fn required_scope(operation: &str) -> Option<Scope> {
    Some(match operation {
        "ping" | "protocol.hello" | "runtime.status" | "idb.integrity" | "database.snapshot" | "database.stats"
        | "document.get" | "document.get_at" | "document.query" | "document.count" | "document.aggregate"
        | "intent.get" | "intent.list" | "intent.query" | "intent.explain" | "relation.list" => Scope::Read,
        "document.put" | "document.delete" | "document.batch" | "intent.create" | "intent.update"
        | "intent.delete" | "relation.create" => Scope::Write,
        "token.create" | "token.list" | "token.revoke" => Scope::Admin,
        _ => return None,
    })
}

/// Operations advertised by `protocol.hello` (sorted).
pub const OPERATIONS: [&str; 26] = [
    "database.snapshot", "database.stats", "document.aggregate", "document.batch", "document.count", "document.delete",
    "document.get", "document.get_at", "document.put", "document.query", "idb.integrity", "intent.create",
    "intent.delete", "intent.explain", "intent.get", "intent.list", "intent.query", "intent.update", "ping",
    "protocol.hello", "relation.create", "relation.list", "runtime.status", "token.create", "token.list", "token.revoke",
];

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn digest(secret: &str) -> String {
    let hash = Sha256::digest(secret.as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `iql_` + 64 hex characters (256 bits from the operating system RNG).
pub fn new_secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("random source unavailable: {e}"))?;
    Ok(format!("iql_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

pub fn valid_token_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'_' || *b == b'-')
}

#[derive(Clone, Debug, PartialEq)]
pub struct TokenInfo {
    pub name: String,
    pub tenant: String,
    pub scope: Scope,
    pub hash: String,
    pub created_at: f64,
    pub expires_at: Option<f64>,
    pub revoked: bool,
}

impl TokenInfo {
    pub fn status(&self, now: f64) -> &'static str {
        if self.revoked {
            "revoked"
        } else if self.expires_at.map_or(false, |at| at <= now) {
            "expired"
        } else {
            "active"
        }
    }

    pub fn to_record(&self) -> Value {
        json!({"name": self.name, "hash": self.hash, "scope": self.scope.name(),
               "created_at": self.created_at, "expires_at": self.expires_at, "revoked": self.revoked})
    }

    pub fn from_record(tenant: &str, record: &Value) -> Option<TokenInfo> {
        Some(TokenInfo {
            name: record.get("name")?.as_str()?.to_owned(),
            tenant: tenant.to_owned(),
            scope: Scope::parse(record.get("scope")?.as_str()?)?,
            hash: record.get("hash")?.as_str()?.to_owned(),
            created_at: record.get("created_at").and_then(Value::as_f64).unwrap_or(0.0),
            expires_at: record.get("expires_at").and_then(Value::as_f64),
            revoked: record.get("revoked").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    pub fn public_view(&self, now: f64) -> Value {
        json!({"name": self.name, "scope": self.scope.name(), "status": self.status(now),
               "created_at": self.created_at, "expires_at": self.expires_at})
    }
}

#[derive(Default)]
pub struct TokenCache {
    by_hash: RwLock<HashMap<String, TokenInfo>>,
}

impl TokenCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, info: TokenInfo) {
        if let Ok(mut map) = self.by_hash.write() {
            map.retain(|_, existing| !(existing.tenant == info.tenant && existing.name == info.name));
            map.insert(info.hash.clone(), info);
        }
    }

    /// Valid (not revoked, not expired) token for this secret, or None.
    pub fn authenticate(&self, secret: &str, now: f64) -> Option<TokenInfo> {
        let map = self.by_hash.read().ok()?;
        let info = map.get(&digest(secret))?;
        if info.status(now) == "active" {
            Some(info.clone())
        } else {
            None
        }
    }

    pub fn list(&self, tenant: &str) -> Vec<TokenInfo> {
        let mut items: Vec<TokenInfo> = match self.by_hash.read() {
            Ok(map) => map.values().filter(|t| t.tenant == tenant).cloned().collect(),
            Err(_) => Vec::new(),
        };
        items.sort_by(|a, b| a.created_at.partial_cmp(&b.created_at).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.name.cmp(&b.name)));
        items
    }

    pub fn get(&self, tenant: &str, name: &str) -> Option<TokenInfo> {
        self.by_hash.read().ok()?.values().find(|t| t.tenant == tenant && t.name == name).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, secret: &str, scope: Scope, expires_at: Option<f64>, revoked: bool) -> TokenInfo {
        TokenInfo { name: name.into(), tenant: "t".into(), scope, hash: digest(secret), created_at: 1.0, expires_at, revoked }
    }

    #[test]
    fn scopes_are_ordered() {
        assert!(Scope::Admin.allows(Scope::Write) && Scope::Admin.allows(Scope::Read));
        assert!(Scope::Write.allows(Scope::Read) && !Scope::Write.allows(Scope::Admin));
        assert!(!Scope::Read.allows(Scope::Write));
        assert_eq!(Scope::parse("write"), Some(Scope::Write));
        assert_eq!(Scope::parse("root"), None);
    }

    #[test]
    fn every_operation_has_a_scope() {
        assert_eq!(required_scope("intent.get"), Some(Scope::Read));
        assert_eq!(required_scope("document.query"), Some(Scope::Read));
        assert_eq!(required_scope("intent.update"), Some(Scope::Write));
        assert_eq!(required_scope("token.create"), Some(Scope::Admin));
        assert_eq!(required_scope("nope"), None);
    }

    #[test]
    fn advertised_operations_all_have_a_scope() {
        for operation in OPERATIONS { assert!(required_scope(operation).is_some(), "{operation}"); }
        assert!(required_scope("token.revoke").is_some());
    }

    #[test]
    fn digest_is_sha256_hex() {
        assert_eq!(digest("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn secrets_are_random_and_well_formed() {
        let a = new_secret().unwrap();
        let b = new_secret().unwrap();
        assert!(a.starts_with("iql_") && a.len() == 68 && a != b);
    }

    #[test]
    fn token_names_are_validated() {
        assert!(valid_token_name("app-compta") && valid_token_name("a.b_c-1"));
        assert!(!valid_token_name("") && !valid_token_name("-x") && !valid_token_name("a b") && !valid_token_name(&"x".repeat(65)));
    }

    #[test]
    fn cache_rejects_revoked_expired_and_unknown_tokens() {
        let cache = TokenCache::new();
        cache.insert(info("ok", "secret-ok", Scope::Write, None, false));
        cache.insert(info("old", "secret-old", Scope::Read, Some(5.0), false));
        cache.insert(info("gone", "secret-gone", Scope::Read, None, true));
        assert_eq!(cache.authenticate("secret-ok", 10.0).unwrap().scope, Scope::Write);
        assert!(cache.authenticate("secret-old", 10.0).is_none());
        assert!(cache.authenticate("secret-old", 4.0).is_some());
        assert!(cache.authenticate("secret-gone", 10.0).is_none());
        assert!(cache.authenticate("nope", 10.0).is_none());
        assert_eq!(cache.list("t").len(), 3);
        assert_eq!(cache.list("other").len(), 0);
        // replacing a record (revocation) supersedes the old entry
        cache.insert(info("ok", "secret-ok", Scope::Write, None, true));
        assert!(cache.authenticate("secret-ok", 10.0).is_none());
        assert_eq!(cache.list("t").len(), 3);
    }

    #[test]
    fn records_round_trip_and_hide_the_hash_in_public_views() {
        let original = info("n", "s", Scope::Admin, Some(99.0), false);
        let back = TokenInfo::from_record("t", &original.to_record()).unwrap();
        assert_eq!(back, original);
        let view = original.public_view(1.0);
        assert!(view.get("hash").is_none());
        assert_eq!(view["status"], "active");
    }
}
