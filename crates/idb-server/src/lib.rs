//! Bounded, authenticated TCP server for IDB over IQLP/1.
//!
//! This server is intentionally single-process: each tenant database is opened
//! once and served through a bounded writer actor with MVCC snapshots, preserving
//! the single-WAL-sequencer contract while allowing concurrent network sessions.
 //! Put it behind a TLS reverse proxy or
//! private network when TLS is not configured; rustls provides TLS 1.2/1.3.
use idb_core::{AdmissionController, AdmissionLimits, BatchOperation, MvccDatabase, MvccTransaction, Snapshot, StoreError, TenantId, TenantScope};
use iqlp::{server::{serve_stream, RequestHandler}, ProtocolErrorBody, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, fs::File, io::{BufReader, BufWriter, Read, Write}, net::{TcpListener, TcpStream, SocketAddr}, path::PathBuf, sync::{Arc, Mutex}};
use thiserror::Error;

mod auth;
mod intent_ops;
mod query_ops;

#[derive(Clone, Debug)]
pub struct TenantConfig {
    pub id: String,
    pub token: String,
    pub database_path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct TlsFiles { pub certificate_chain: PathBuf, pub private_key: PathBuf }

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub bind: SocketAddr,
    pub tls: Option<TlsFiles>,
    pub max_connections: usize,
    pub max_requests_per_tenant: usize,
    pub tenants: Vec<TenantConfig>,
}

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("invalid server configuration: {0}")]
    InvalidConfig(String),
    #[error("network error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database error: {0}")]
    Database(String),
}

struct TenantDatabase { id: TenantId, database: MvccDatabase }
struct Shared {
    /// Tokens declared in the manifest: always `admin` scope.
    tenants_by_token: HashMap<String, Arc<TenantDatabase>>,
    tenants_by_id: HashMap<String, Arc<TenantDatabase>>,
    /// Named, revocable tokens stored (hashed) inside each tenant database.
    registry: auth::TokenCache,
    connection_admission: AdmissionController,
    request_admission: AdmissionController,
}

pub struct IdbServer { listener: TcpListener, shared: Arc<Shared>, tls: Option<Arc<rustls::ServerConfig>> }

impl IdbServer {
    /// Bind and open every configured tenant database before accepting traffic.
    pub fn bind(config: ServerConfig) -> Result<Self, ServerError> {
        if config.max_connections == 0 || config.max_requests_per_tenant == 0 || config.tenants.is_empty() {
            return Err(ServerError::InvalidConfig("connection/request limits and tenant list must be non-empty and positive".into()));
        }
        let tls = config.tls.as_ref().map(load_tls_config).transpose()?.map(Arc::new);
        let mut tokens = HashMap::new();
        let mut tenants_by_id: HashMap<String, Arc<TenantDatabase>> = HashMap::new();
        let registry = auth::TokenCache::new();
        let mut tenant_ids = std::collections::HashSet::new();
        for tenant in config.tenants {
            if tenant.token.len() < 24 || tenant.token.trim() != tenant.token {
                return Err(ServerError::InvalidConfig(format!("token for tenant '{}' must contain at least 24 non-padding characters", tenant.id)));
            }
            let id = TenantId::new(tenant.id.clone()).map_err(|e| ServerError::InvalidConfig(e.to_string()))?;
            if !tenant_ids.insert(tenant.id.clone()) { return Err(ServerError::InvalidConfig(format!("duplicate tenant id '{}'", tenant.id))); }
            if tokens.contains_key(&tenant.token) { return Err(ServerError::InvalidConfig("duplicate tenant token".into())); }
            let database = MvccDatabase::open(&tenant.database_path, config.max_requests_per_tenant.saturating_mul(2).max(16)).map_err(|e| ServerError::Database(e.to_string()))?;
            let tenant_db = Arc::new(TenantDatabase { id, database });
            load_registry_tokens(&tenant_db, &registry).map_err(|e| ServerError::Database(e.message))?;
            tenants_by_id.insert(tenant.id.clone(), tenant_db.clone());
            tokens.insert(tenant.token, tenant_db);
        }
        let connection_admission = AdmissionController::new(AdmissionLimits {
            max_global: config.max_connections,
            max_per_tenant: config.max_connections,
        }).map_err(|e| ServerError::InvalidConfig(e.to_string()))?;
        let request_global = config.max_connections.saturating_mul(config.max_requests_per_tenant).max(config.max_connections);
        let request_admission = AdmissionController::new(AdmissionLimits {
            max_global: request_global,
            max_per_tenant: config.max_requests_per_tenant,
        }).map_err(|e| ServerError::InvalidConfig(e.to_string()))?;
        let listener = TcpListener::bind(config.bind)?;
        Ok(Self { listener, shared: Arc::new(Shared { tenants_by_token: tokens, tenants_by_id, registry, connection_admission, request_admission }), tls })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, ServerError> { Ok(self.listener.local_addr()?) }

    /// Accept sessions until the listener fails. Each session is handled by a
    /// dedicated thread; the connection admission permit bounds thread count.
    pub fn run(self) -> Result<(), ServerError> {
        for incoming in self.listener.incoming() {
            let stream = incoming?;
            let permit = match self.shared.connection_admission.acquire("tcp-connections") {
                Ok(permit) => permit,
                Err(_) => { reject_busy(stream); continue; }
            };
            let shared = self.shared.clone();
            let tls = self.tls.clone();
            std::thread::Builder::new().name("iqlp-session".into()).spawn(move || {
                let _permit = permit;
                let _ = serve_connection(stream, shared, tls);
            })?;
        }
        Ok(())
    }
}

fn reject_busy(mut stream: TcpStream) {
    use std::io::Write;
    let body = json!({"protocol":"IQLP/1","type":"response","request_id":"busy","ok":false,
        "error":{"code":"SERVER_BUSY","message":"maximum concurrent connections reached"}});
    let mut bytes = serde_json::to_vec(&body).unwrap_or_default();
    bytes.push(b'\n');
    let _ = stream.write_all(&bytes);
}

fn load_tls_config(files: &TlsFiles) -> Result<rustls::ServerConfig, ServerError> {
    let cert_file = File::open(&files.certificate_chain).map_err(|e| ServerError::InvalidConfig(format!("cannot open TLS certificate chain: {e}")))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(cert_file)).collect::<Result<Vec<_>,_>>()
        .map_err(|e| ServerError::InvalidConfig(format!("invalid TLS certificate chain: {e}")))?;
    if certs.is_empty() { return Err(ServerError::InvalidConfig("TLS certificate chain is empty".into())); }
    let key_file = File::open(&files.private_key).map_err(|e| ServerError::InvalidConfig(format!("cannot open TLS private key: {e}")))?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_file))
        .map_err(|e| ServerError::InvalidConfig(format!("invalid TLS private key: {e}")))?
        .ok_or_else(|| ServerError::InvalidConfig("TLS private key not found".into()))?;
    rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(certs,key)
        .map_err(|e| ServerError::InvalidConfig(format!("TLS certificate/key mismatch: {e}")))
}

#[derive(Clone)]
struct SharedTlsStream(Arc<Mutex<rustls::StreamOwned<rustls::ServerConnection,TcpStream>>>);
impl Read for SharedTlsStream {
    fn read(&mut self,b:&mut [u8])->std::io::Result<usize>{
        self.0.lock().map_err(|_|std::io::Error::new(std::io::ErrorKind::Other,"TLS lock poisoned"))?.read(b)
    }
}
impl Write for SharedTlsStream {
    fn write(&mut self,b:&[u8])->std::io::Result<usize>{
        self.0.lock().map_err(|_|std::io::Error::new(std::io::ErrorKind::Other,"TLS lock poisoned"))?.write(b)
    }
    fn flush(&mut self)->std::io::Result<()>{
        self.0.lock().map_err(|_|std::io::Error::new(std::io::ErrorKind::Other,"TLS lock poisoned"))?.flush()
    }
}
fn serve_connection(stream:TcpStream,shared:Arc<Shared>,tls:Option<Arc<rustls::ServerConfig>>)->std::io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut handler=IdbHandler{shared};
    if let Some(config)=tls {
        let conn=rustls::ServerConnection::new(config).map_err(|e|std::io::Error::new(std::io::ErrorKind::InvalidInput,e))?;
        let stream=SharedTlsStream(Arc::new(Mutex::new(rustls::StreamOwned::new(conn,stream))));
        let mut reader=BufReader::new(stream.clone());
        let mut writer=BufWriter::new(stream);
        serve_stream(&mut reader,&mut writer,&mut handler).map(|_|())
    } else {
        let mut reader=BufReader::new(stream.try_clone()?);
        let mut writer=BufWriter::new(stream);
        serve_stream(&mut reader,&mut writer,&mut handler).map(|_|())
    }
}

struct IdbHandler { shared: Arc<Shared> }
impl RequestHandler for IdbHandler {
    fn handle(&mut self, request: &Request) -> Result<Value, ProtocolErrorBody> {
        // Bearer token: IQLP envelope `auth.bearer` (Python SDK) or, for older clients, `payload.token`.
        let token = request.auth.get("bearer").and_then(Value::as_str)
            .or_else(|| request.payload.get("token").and_then(Value::as_str))
            .ok_or_else(|| err("UNAUTHENTICATED", "authentication required"))?;
        let (tenant, granted) = if let Some(tenant) = self.shared.tenants_by_token.get(token) {
            (tenant.clone(), auth::Scope::Admin)
        } else if let Some(info) = self.shared.registry.authenticate(token, auth::now_secs()) {
            let tenant = self.shared.tenants_by_id.get(&info.tenant).cloned()
                .ok_or_else(|| err("UNAUTHENTICATED", "invalid credentials"))?;
            (tenant, info.scope)
        } else {
            return Err(err("UNAUTHENTICATED", "invalid credentials"));
        };
        let required = auth::required_scope(request.operation.as_str())
            .ok_or_else(|| err("UNKNOWN_OPERATION", "unknown operation"))?;
        if !granted.allows(required) {
            return Err(err("FORBIDDEN", "insufficient permissions"));
        }
        let _request_permit = self.shared.request_admission.acquire(tenant.id.as_str().to_owned())
            .map_err(|e| err("RATE_LIMITED", &e.to_string()))?;
        let scope = TenantScope::new(tenant.id.clone());
        if matches!(request.operation.as_str(), "document.put" | "document.get" | "document.get_at" | "document.delete") {
            reject_reserved(required_string(&request.payload, "id")?)?;
        }
        match request.operation.as_str() {
            "ping" => Ok(json!({"status":"ok","tenant":tenant.id.as_str()})),
            "database.snapshot" => {
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                Ok(json!({"revision":snapshot.revision}))
            }
            "document.put" => {
                let id = required_string(&request.payload, "id")?;
                let value = request.payload.get("value").ok_or_else(|| err("INVALID_ARGUMENT", "value is required"))?;
                let key = scope.document_key(id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let bytes = serde_json::to_vec(value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let revision = tenant.database.put(key, bytes).map_err(db_error)?;
                Ok(json!({"stored":true,"id":id,"revision":revision}))
            }
            "document.get" => {
                let id = required_string(&request.payload, "id")?;
                let key = scope.document_key(id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                match tenant.database.get(&key).map_err(db_error)? {
                    Some(document) => {
                        let value: Value = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &e.to_string()))?;
                        Ok(json!({"id":id,"value":value}))
                    }
                    None => Err(err("NOT_FOUND", "document does not exist")),
                }
            }
            "document.get_at" => {
                let id = required_string(&request.payload, "id")?;
                let revision = request.payload.get("snapshot_revision").and_then(Value::as_u64)
                    .ok_or_else(|| err("INVALID_ARGUMENT", "snapshot_revision must be an unsigned integer"))?;
                let key = scope.document_key(id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                match tenant.database.get_at(Snapshot { revision }, &key).map_err(db_error)? {
                    Some(document) => {
                        let value: Value = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &e.to_string()))?;
                        Ok(json!({"id":id,"value":value,"snapshot_revision":revision}))
                    }
                    None => Err(err("NOT_FOUND", "document does not exist at the requested snapshot")),
                }
            }
            "document.delete" => {
                let id = required_string(&request.payload, "id")?;
                let key = scope.document_key(id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let (deleted, revision) = tenant.database.delete(&key).map_err(db_error)?;
                Ok(json!({"deleted":deleted,"id":id,"revision":revision}))
            }
            "document.batch" => {
                let items = request.payload.get("operations").and_then(Value::as_array)
                    .ok_or_else(|| err("INVALID_ARGUMENT", "operations must be an array"))?;
                if items.is_empty() || items.len() > 1000 {
                    return Err(err("INVALID_ARGUMENT", "batch must contain between 1 and 1000 operations"));
                }
                if request.payload.get("expected_revision").is_some()
                    && request.payload.get("expected_revision").and_then(Value::as_u64).is_none() {
                    return Err(err("INVALID_ARGUMENT", "expected_revision must be an unsigned integer"));
                }
                let mut operations = Vec::with_capacity(items.len());
                for item in items {
                    let kind = required_string(item, "type")?;
                    let id = required_string(item, "id")?;
                    reject_reserved(id)?;
                    let key = scope.document_key(id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                    match kind {
                        "put" => {
                            let value = item.get("value").ok_or_else(|| err("INVALID_ARGUMENT", "put operation requires value"))?;
                            let bytes = serde_json::to_vec(value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                            operations.push(BatchOperation::Put { id:key, payload:bytes, indexes:Vec::new() });
                        }
                        "delete" => operations.push(BatchOperation::Delete { id:key }),
                        _ => return Err(err("INVALID_ARGUMENT", "batch operation type must be put or delete")),
                    }
                }
                let mut tx = if let Some(revision) = request.payload.get("expected_revision").and_then(Value::as_u64) {
                    tenant.database.begin_at(Snapshot { revision }).map_err(db_error)?
                } else {
                    tenant.database.begin().map_err(db_error)?
                };
                for operation in operations {
                    match operation {
                        BatchOperation::Put { id, payload, indexes: _ } => {
                            let value: Value = serde_json::from_slice(&payload).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                            tx.put(id, serde_json::to_vec(&value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?).map_err(db_error)?;
                        }
                        BatchOperation::Delete { id } => tx.delete(id).map_err(db_error)?,
                    }
                }
                let (committed, revision) = tx.commit().map_err(db_error)?;
                Ok(json!({"committed":committed,"revision":revision}))
            }
            "document.query" => {
                let spec = query_ops::QuerySpec::from_payload(&request.payload).map_err(qerr)?;
                // Stream the snapshot: only ids and sort keys of matching documents stay in memory.
                let mut collector = query_ops::QueryCollector::new(&spec);
                let revision = visit_docs(&tenant, &scope, &request.payload, spec.prefix.as_deref(), |doc| collector.add(doc))?;
                let (total, page_ids) = collector.finish();
                // Re-read only the requested page, at the same snapshot.
                let mut documents: Vec<Value> = Vec::with_capacity(page_ids.len());
                for id in page_ids {
                    let key = scope.document_key(&id).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                    if let Some(document) = tenant.database.get_at(Snapshot { revision }, &key).map_err(db_error)? {
                        let value: Value = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &format!("{id}: {e}")))?;
                        documents.push(json!({"id":id,"value":value}));
                    }
                }
                Ok(json!({"documents":documents,"total":total,"limit":spec.limit,"offset":spec.offset,"snapshot_revision":revision}))
            }
            "document.count" => {
                let predicates = query_ops::parse_predicates(request.payload.get("where")).map_err(qerr)?;
                let prefix = query_ops::parse_prefix(&request.payload).map_err(qerr)?;
                let mut count = 0usize;
                let revision = visit_docs(&tenant, &scope, &request.payload, prefix.as_deref(), |doc| {
                    if query_ops::matches_all(&predicates, &doc.value) { count += 1; }
                })?;
                Ok(json!({"count":count,"snapshot_revision":revision}))
            }
            "document.aggregate" => {
                let predicates = query_ops::parse_predicates(request.payload.get("where")).map_err(qerr)?;
                let prefix = query_ops::parse_prefix(&request.payload).map_err(qerr)?;
                let group_by = query_ops::parse_group_by(request.payload.get("group_by")).map_err(qerr)?;
                let specs = query_ops::parse_aggregates(request.payload.get("aggregates")).map_err(qerr)?;
                let mut aggregator = query_ops::Aggregator::new(&predicates, &group_by, &specs);
                let revision = visit_docs(&tenant, &scope, &request.payload, prefix.as_deref(), |doc| aggregator.add(doc))?;
                Ok(json!({"groups":aggregator.finish(),"snapshot_revision":revision}))
            }
            "protocol.hello" => Ok(json!({
                "protocol":"IQLP/1","revision":2,"server":"idb-server","server_version":env!("CARGO_PKG_VERSION"),
                "operations":auth::OPERATIONS,"max_message_bytes":iqlp::MAX_FRAME_BYTES,
                "tenant":tenant.id.as_str(),"scope":granted.name()})),
            "runtime.status" => {
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let (mut intents, mut relations, mut documents) = (0usize, 0usize, 0usize);
                for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
                    let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
                    if app_id.starts_with(intent_ops::INTENT_PREFIX) { intents += 1; }
                    else if app_id.starts_with(intent_ops::RELATION_PREFIX) { relations += 1; }
                    else if !app_id.starts_with(intent_ops::RESERVED_PREFIX) { documents += 1; }
                }
                Ok(json!({"runtime":"READY","iql_version":env!("CARGO_PKG_VERSION"),"storage":"IDB",
                    "sequence":snapshot.revision,"tenant":tenant.id.as_str(),
                    "counts":{"intents":intents,"relations":relations,"documents":documents}}))
            }
            "idb.integrity" => {
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let mut issues: Vec<String> = Vec::new();
                let (mut checked, mut intent_ids, mut relations) = (0usize, std::collections::HashSet::new(), Vec::new());
                for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
                    let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
                    if app_id.starts_with(intent_ops::RESERVED_PREFIX) { continue; }
                    let Some(document) = tenant.database.get_at(snapshot, &key).map_err(db_error)? else { continue; };
                    checked += 1;
                    let value: Value = match serde_json::from_slice(&document.payload) {
                        Ok(value) => value,
                        Err(e) => { issues.push(format!("{app_id}: payload is not valid JSON ({e})")); continue; }
                    };
                    if app_id.starts_with(intent_ops::INTENT_PREFIX) {
                        match intent_ops::parse_intent(&value) {
                            Ok(intent) => {
                                if intent_ops::intent_doc_id(&intent.id) != app_id { issues.push(format!("{app_id}: stored under a different id ({})", intent.id)); }
                                intent_ids.insert(intent.id);
                            }
                            Err(e) => issues.push(format!("{app_id}: {e}")),
                        }
                    } else if app_id.starts_with(intent_ops::RELATION_PREFIX) {
                        match intent_ops::parse_relation(&value) {
                            Ok(relation) => relations.push((app_id.to_owned(), relation)),
                            Err(e) => issues.push(format!("{app_id}: {e}")),
                        }
                    }
                }
                for (app_id, relation) in &relations {
                    for endpoint in [&relation.source_id, &relation.target_id] {
                        if !intent_ids.contains(endpoint) { issues.push(format!("{app_id}: dangling endpoint '{endpoint}'")); }
                    }
                }
                Ok(json!({"ok":issues.is_empty(),"checked_documents":checked,"checked_intents":intent_ids.len(),
                    "checked_relations":relations.len(),"issues":issues,"snapshot_revision":snapshot.revision}))
            }
            "intent.create" => {
                let intent = intent_ops::parse_intent(request.payload.get("intent").ok_or_else(|| err("INVALID_ARGUMENT", "intent is required"))?).map_err(invalid)?;
                let key = scope.document_key(&intent_ops::intent_doc_id(&intent.id)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let value = intent_ops::intent_to_value(&intent);
                let bytes = serde_json::to_vec(&value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                commit_with(&tenant, |tx| {
                    if tx.get(&key).map_err(db_error)?.is_some() {
                        return Err(err("CONFLICT", &format!("duplicate intent id: {}", intent.id)));
                    }
                    tx.put(key.clone(), bytes.clone()).map_err(db_error)
                })?;
                Ok(value)
            }
            "intent.get" => {
                let id = required_string(&request.payload, "intent_id")?;
                let key = scope.document_key(&intent_ops::intent_doc_id(id)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                match tenant.database.get(&key).map_err(db_error)? {
                    Some(document) => serde_json::from_slice::<Value>(&document.payload).map_err(|e| err("INTERNAL", &format!("{id}: {e}"))),
                    None => Err(err("NOT_FOUND", &format!("not found: {id}"))),
                }
            }
            "intent.update" => {
                let mut data = request.payload.get("intent").cloned().ok_or_else(|| err("INVALID_ARGUMENT", "intent is required"))?;
                let expected = request.payload.get("expected_revision").and_then(Value::as_u64)
                    .ok_or_else(|| err("INVALID_ARGUMENT", "expected_revision must be an unsigned integer"))?;
                let object = data.as_object_mut().ok_or_else(|| err("INVALID_ARGUMENT", "intent must be an object"))?;
                object.insert("revision".into(), json!(expected.saturating_add(1)));
                let intent = intent_ops::parse_intent(&data).map_err(invalid)?;
                let key = scope.document_key(&intent_ops::intent_doc_id(&intent.id)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let value = intent_ops::intent_to_value(&intent);
                let bytes = serde_json::to_vec(&value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                commit_with(&tenant, |tx| {
                    let current = tx.get(&key).map_err(db_error)?.ok_or_else(|| err("NOT_FOUND", &format!("not found: {}", intent.id)))?;
                    let stored: Value = serde_json::from_slice(&current.payload).map_err(|e| err("INTERNAL", &e.to_string()))?;
                    if stored.get("revision").and_then(Value::as_u64) != Some(expected) {
                        return Err(err("CONFLICT", "revision conflict"));
                    }
                    tx.put(key.clone(), bytes.clone()).map_err(db_error)
                })?;
                Ok(value)
            }
            "intent.delete" => {
                let id = required_string(&request.payload, "intent_id")?;
                let key = scope.document_key(&intent_ops::intent_doc_id(id)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                commit_with(&tenant, |tx| {
                    if tx.get(&key).map_err(db_error)?.is_none() {
                        return Err(err("NOT_FOUND", &format!("not found: {id}")));
                    }
                    for (relation_key, relation) in load_relation_docs(&tenant, &scope, tx.snapshot())? {
                        if relation.source_id == id || relation.target_id == id {
                            tx.delete(relation_key).map_err(db_error)?;
                        }
                    }
                    tx.delete(key.clone()).map_err(db_error)
                })?;
                Ok(json!({"deleted":true,"intent_id":id}))
            }
            "intent.list" => {
                let domain = match request.payload.get("domain") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(domain)) => Some(domain.as_str()),
                    Some(_) => return Err(err("INVALID_ARGUMENT", "domain must be a string")),
                };
                let limit = request.payload.get("limit").map_or(Some(100), Value::as_u64);
                let offset = request.payload.get("offset").map_or(Some(0), Value::as_u64);
                let (Some(limit), Some(offset)) = (limit, offset) else {
                    return Err(err("INVALID_ARGUMENT", "limit must be 1..1000 and offset >= 0"));
                };
                if !(1..=1000).contains(&limit) {
                    return Err(err("INVALID_ARGUMENT", "limit must be 1..1000 and offset >= 0"));
                }
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let intents = load_intents(&tenant, &scope, snapshot)?;
                let (total, page) = intent_ops::list_intents(&intents, domain, limit as usize, offset as usize);
                Ok(json!({"total":total,"intents":page}))
            }
            "intent.query" => {
                let statement = request.payload.get("statement").and_then(Value::as_str)
                    .ok_or_else(|| err("INVALID_ARGUMENT", "statement must be a string"))?;
                if request.payload.get("explain").and_then(Value::as_bool) == Some(true) {
                    return Ok(json!({"plan":intent_ops::explain_statement(statement).map_err(invalid)?}));
                }
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let intents = load_intents(&tenant, &scope, snapshot)?;
                let relations: Vec<_> = load_relation_docs(&tenant, &scope, snapshot)?.into_iter().map(|(_, r)| r).collect();
                let outcome = intent_ops::execute_statement(statement, &intents, &relations).map_err(invalid)?;
                Ok(json!({
                    "roots":outcome.roots.iter().map(intent_ops::intent_to_value).collect::<Vec<_>>(),
                    "related":outcome.related.iter().map(intent_ops::intent_to_value).collect::<Vec<_>>(),
                    "plan":outcome.plan,"snapshot_revision":snapshot.revision}))
            }
            "intent.explain" => {
                let id = required_string(&request.payload, "intent_id")?;
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let intents = load_intents(&tenant, &scope, snapshot)?;
                let intent = intents.iter().find(|i| i.id == id).ok_or_else(|| err("NOT_FOUND", &format!("not found: {id}")))?;
                let relations: Vec<_> = load_relation_docs(&tenant, &scope, snapshot)?.into_iter().map(|(_, r)| r).collect();
                Ok(intent_ops::explain_intent(intent, &relations))
            }
            "relation.create" => {
                let relation = intent_ops::parse_relation(&request.payload).map_err(invalid)?;
                let key = scope.document_key(&intent_ops::relation_doc_id(&relation.source_id, &relation.relation_type, &relation.target_id))
                    .map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let value = intent_ops::relation_to_value(&relation);
                let bytes = serde_json::to_vec(&value).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                commit_with(&tenant, |tx| {
                    for endpoint in [&relation.source_id, &relation.target_id] {
                        let endpoint_key = scope.document_key(&intent_ops::intent_doc_id(endpoint)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                        if tx.get(&endpoint_key).map_err(db_error)?.is_none() {
                            return Err(err("INVALID_ARGUMENT", "both related intents must be registered"));
                        }
                    }
                    if tx.get(&key).map_err(db_error)?.is_some() {
                        return Err(err("CONFLICT", "duplicate relation"));
                    }
                    tx.put(key.clone(), bytes.clone()).map_err(db_error)
                })?;
                Ok(value)
            }
            "relation.list" => {
                let filter = match request.payload.get("intent_id") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(id)) => Some(id.as_str()),
                    Some(_) => return Err(err("INVALID_ARGUMENT", "intent_id must be a string")),
                };
                let snapshot = tenant.database.snapshot().map_err(db_error)?;
                let mut relations: Vec<Value> = load_relation_docs(&tenant, &scope, snapshot)?.into_iter()
                    .filter(|(_, r)| filter.map_or(true, |id| r.source_id == id || r.target_id == id))
                    .map(|(_, r)| intent_ops::relation_to_value(&r)).collect();
                relations.sort_by_key(|r| (r["source_id"].to_string(), r["relation_type"].to_string(), r["target_id"].to_string()));
                Ok(json!({"relations":relations}))
            }
            "token.create" => {
                let name = required_string(&request.payload, "name")?;
                if !auth::valid_token_name(name) {
                    return Err(err("INVALID_ARGUMENT", "name must be 1-64 chars: letters, digits, . _ -"));
                }
                let scope_name = request.payload.get("scope").and_then(Value::as_str).unwrap_or("read");
                let token_scope = auth::Scope::parse(scope_name).ok_or_else(|| err("INVALID_ARGUMENT", "scope must be read, write or admin"))?;
                let expires_at = match request.payload.get("expires_days") {
                    None | Some(Value::Null) => None,
                    Some(days) => {
                        let days = days.as_f64().filter(|d| *d > 0.0 && *d <= 3650.0)
                            .ok_or_else(|| err("INVALID_ARGUMENT", "expires_days must be in 0..3650"))?;
                        Some(auth::now_secs() + days * 86400.0)
                    }
                };
                let secret = auth::new_secret().map_err(|e| err("INTERNAL", &e))?;
                let info = auth::TokenInfo { name: name.to_owned(), tenant: tenant.id.as_str().to_owned(), scope: token_scope,
                    hash: auth::digest(&secret), created_at: auth::now_secs(), expires_at, revoked: false };
                let key = scope.document_key(&format!("{}{}", auth::TOKEN_PREFIX, name)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let bytes = serde_json::to_vec(&info.to_record()).map_err(|e| err("INTERNAL", &e.to_string()))?;
                commit_with(&tenant, |tx| {
                    if tx.get(&key).map_err(db_error)?.is_some() {
                        return Err(err("CONFLICT", &format!("token '{name}' already exists (revoke it or choose another name)")));
                    }
                    tx.put(key.clone(), bytes.clone()).map_err(db_error)
                })?;
                self.shared.registry.insert(info.clone());
                Ok(json!({"name":info.name,"scope":info.scope.name(),"expires_at":info.expires_at,"token":secret}))
            }
            "token.list" => {
                let now = auth::now_secs();
                let tokens: Vec<Value> = self.shared.registry.list(tenant.id.as_str()).iter().map(|t| t.public_view(now)).collect();
                Ok(json!({"tokens":tokens}))
            }
            "token.revoke" => {
                let name = required_string(&request.payload, "name")?;
                let key = scope.document_key(&format!("{}{}", auth::TOKEN_PREFIX, name)).map_err(|e| err("INVALID_ARGUMENT", &e.to_string()))?;
                let revoked = commit_with(&tenant, |tx| {
                    let current = tx.get(&key).map_err(db_error)?.ok_or_else(|| err("NOT_FOUND", &format!("not found: {name}")))?;
                    let record: Value = serde_json::from_slice(&current.payload).map_err(|e| err("INTERNAL", &e.to_string()))?;
                    let mut info = auth::TokenInfo::from_record(tenant.id.as_str(), &record).ok_or_else(|| err("INTERNAL", "corrupt token record"))?;
                    info.revoked = true;
                    let bytes = serde_json::to_vec(&info.to_record()).map_err(|e| err("INTERNAL", &e.to_string()))?;
                    tx.put(key.clone(), bytes).map_err(db_error)?;
                    Ok(info)
                })?.0;
                self.shared.registry.insert(revoked);
                Ok(json!({"revoked":true,"name":name}))
            }
            "database.stats" => {
                let stats = tenant.database.stats().map_err(db_error)?;
                let logical_documents = tenant.database.live_document_count();
                Ok(json!({"documents":logical_documents,"document_versions":stats.documents,
                    "index_names":stats.index_names,"index_entries":stats.index_entries,
                    "log_records":stats.log_records,
                    "live_payload_bytes":stats.live_payload_bytes,"data_file_bytes":stats.data_file_bytes}))
            }
            _ => Err(err("UNKNOWN_OPERATION", "operation is not supported by this IDB server")),
        }
    }
}

fn required_string<'a>(payload: &'a Value, key: &str) -> Result<&'a str, ProtocolErrorBody> {
    payload.get(key).and_then(Value::as_str).filter(|v| !v.is_empty())
        .ok_or_else(|| err("INVALID_ARGUMENT", &format!("'{key}' must be a non-empty string")))
}
fn err(code: &str, message: &str) -> ProtocolErrorBody { ProtocolErrorBody { code:code.into(), message:message.into() } }
fn db_error(error: StoreError) -> ProtocolErrorBody {
    match error {
        StoreError::RevisionConflict { .. } => err("CONFLICT", &error.to_string()),
        StoreError::InvalidInput(_) => err("INVALID_ARGUMENT", &error.to_string()),
        _ => err("INTERNAL", &error.to_string()),
    }
}
fn invalid(message: String) -> ProtocolErrorBody { err("INVALID_ARGUMENT", &message) }

fn reject_reserved(id: &str) -> Result<(), ProtocolErrorBody> {
    if id.starts_with(intent_ops::RESERVED_PREFIX) {
        return Err(err("FORBIDDEN", "ids starting with '_sys:' are reserved"));
    }
    Ok(())
}

/// Run `body` in an MVCC transaction and commit it, retrying when another writer committed first.
/// `body` may run several times; it must be free of side effects other than staging writes.
fn commit_with<T>(tenant: &TenantDatabase, mut body: impl FnMut(&mut MvccTransaction) -> Result<T, ProtocolErrorBody>)
    -> Result<(T, u64), ProtocolErrorBody> {
    for _ in 0..64 {
        let mut tx = tenant.database.begin().map_err(db_error)?;
        let output = body(&mut tx)?;
        match tx.commit() {
            Ok((_, revision)) => return Ok((output, revision)),
            Err(StoreError::RevisionConflict { .. }) => std::thread::yield_now(),
            Err(error) => return Err(db_error(error)),
        }
    }
    Err(err("CONFLICT", "write contention: retry limit reached"))
}

/// Every intent visible at `snapshot` (documents under `intent:`).
fn load_intents(tenant: &TenantDatabase, scope: &TenantScope, snapshot: Snapshot) -> Result<Vec<iql_core::Intent>, ProtocolErrorBody> {
    let mut intents = Vec::new();
    for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
        let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
        if !app_id.starts_with(intent_ops::INTENT_PREFIX) { continue; }
        let Some(document) = tenant.database.get_at(snapshot, &key).map_err(db_error)? else { continue; };
        let intent = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &format!("{app_id}: {e}")))?;
        intents.push(intent);
    }
    Ok(intents)
}

/// Every relation visible at `snapshot`, with its full tenant key (so callers can delete it).
fn load_relation_docs(tenant: &TenantDatabase, scope: &TenantScope, snapshot: Snapshot)
    -> Result<Vec<(String, iql_core::IntentRelation)>, ProtocolErrorBody> {
    let mut relations = Vec::new();
    for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
        let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
        if !app_id.starts_with(intent_ops::RELATION_PREFIX) { continue; }
        let Some(document) = tenant.database.get_at(snapshot, &key).map_err(db_error)? else { continue; };
        let relation = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &format!("{app_id}: {e}")))?;
        relations.push((key, relation));
    }
    Ok(relations)
}

/// Populate the in-memory token cache from a tenant's stored token records (at startup).
fn load_registry_tokens(tenant: &TenantDatabase, registry: &auth::TokenCache) -> Result<(), ProtocolErrorBody> {
    let scope = TenantScope::new(tenant.id.clone());
    let snapshot = tenant.database.snapshot().map_err(db_error)?;
    for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
        let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
        if !app_id.starts_with(auth::TOKEN_PREFIX) { continue; }
        let Some(document) = tenant.database.get_at(snapshot, &key).map_err(db_error)? else { continue; };
        let record: Value = serde_json::from_slice(&document.payload).map_err(|e| err("INTERNAL", &format!("{app_id}: {e}")))?;
        if let Some(info) = auth::TokenInfo::from_record(tenant.id.as_str(), &record) { registry.insert(info); }
    }
    Ok(())
}

fn qerr(error: query_ops::QueryError) -> ProtocolErrorBody { err("INVALID_ARGUMENT", &error.0) }

/// Visit the tenant's logical documents visible at one snapshot, **one at a time** (each payload is read from
/// disk, decoded, handed to `visit` and dropped), skipping ids outside `prefix` before reading them.
/// Returns the snapshot revision that was used.
fn visit_docs(tenant: &TenantDatabase, scope: &TenantScope, payload: &Value, prefix: Option<&str>, mut visit: impl FnMut(&query_ops::Doc))
    -> Result<u64, ProtocolErrorBody> {
    let revision = match payload.get("snapshot_revision") {
        None | Some(Value::Null) => tenant.database.snapshot().map_err(db_error)?.revision,
        Some(value) => value.as_u64().ok_or_else(|| err("INVALID_ARGUMENT", "snapshot_revision must be an unsigned integer"))?,
    };
    let snapshot = Snapshot { revision };
    for key in tenant.database.ids_at(snapshot).map_err(db_error)? {
        let Ok(app_id) = scope.resolve_document_key(&key) else { continue; };
        if app_id.starts_with(intent_ops::RESERVED_PREFIX) { continue; }
        if let Some(prefix) = prefix {
            if !app_id.starts_with(prefix) { continue; }
        }
        let Some(document) = tenant.database.get_at(snapshot, &key).map_err(db_error)? else { continue; };
        let value: Value = serde_json::from_slice(&document.payload)
            .map_err(|e| err("INTERNAL", &format!("{app_id}: {e}")))?;
        visit(&query_ops::Doc { id: app_id.to_owned(), value });
    }
    Ok(revision)
}

/// Example config loader format for deployment manifests.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TenantManifest { pub id:String, pub token:String, pub database_path:PathBuf }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerManifest {
    pub bind: String,
    #[serde(default)]
    pub tls: Option<TlsManifest>,
    pub max_connections: usize,
    pub max_requests_per_tenant: usize,
    pub tenants: Vec<TenantManifest>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TlsManifest { pub certificate_chain: PathBuf, pub private_key: PathBuf }

impl ServerManifest {
    pub fn into_config(self) -> Result<ServerConfig, ServerError> {
        let bind: SocketAddr = self.bind.parse().map_err(|e| ServerError::InvalidConfig(format!("invalid bind address: {e}")))?;
        Ok(ServerConfig {
            bind,
            tls: self.tls.map(|t| TlsFiles { certificate_chain: t.certificate_chain, private_key: t.private_key }),
            max_connections: self.max_connections,
            max_requests_per_tenant: self.max_requests_per_tenant,
            tenants: self.tenants.into_iter().map(|t| TenantConfig { id:t.id, token:t.token, database_path:t.database_path }).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iqlp::Request;
    use serde_json::json;
    use std::{env, fs, time::{SystemTime, UNIX_EPOCH}};

    fn temp_path(label:&str)->PathBuf {
        let n=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        env::temp_dir().join(format!("iql-server-{label}-{}-{n}.idb",std::process::id()))
    }
    fn request(operation:&str, token:&str, extra:Value)->Request {
        let mut payload=json!({"token":token});
        if let (Some(dst),Some(src))=(payload.as_object_mut(),extra.as_object()) { for (k,v) in src { dst.insert(k.clone(),v.clone()); } }
        Request { protocol:"IQLP/1".into(), message_type:"request".into(), request_id:"test-1".into(), operation:operation.into(), payload, auth:Value::Null }
    }
    #[test]
    fn tenant_token_scopes_document_operations() {
        let path_a=temp_path("a"); let path_b=temp_path("b");
        let cfg=ServerConfig { bind:"127.0.0.1:0".parse().unwrap(), tls:None, max_connections:8, max_requests_per_tenant:4,
            tenants:vec![TenantConfig{id:"tenant_a".into(),token:"a-secure-test-token-0000000001".into(),database_path:path_a.clone()},
                        TenantConfig{id:"tenant_b".into(),token:"b-secure-test-token-0000000002".into(),database_path:path_b.clone()}] };
        let server=IdbServer::bind(cfg).unwrap();
        let mut handler=IdbHandler{shared:server.shared.clone()};
        let put=request("document.put","a-secure-test-token-0000000001",json!({"id":"invoice-1","value":{"amount":125}}));
        assert!(handler.handle(&put).unwrap()["stored"].as_bool().unwrap());
        let get_b=request("document.get","b-secure-test-token-0000000002",json!({"id":"invoice-1"}));
        assert_eq!(handler.handle(&get_b).unwrap_err().code,"NOT_FOUND");
        let get_a=request("document.get","a-secure-test-token-0000000001",json!({"id":"invoice-1"}));
        assert_eq!(handler.handle(&get_a).unwrap()["value"]["amount"],125);

        let snapshot=request("database.snapshot","a-secure-test-token-0000000001",json!({}));
        let revision=handler.handle(&snapshot).unwrap()["revision"].as_u64().unwrap();
        let update=request("document.put","a-secure-test-token-0000000001",json!({"id":"invoice-1","value":{"amount":200}}));
        handler.handle(&update).unwrap();
        let historical=request("document.get_at","a-secure-test-token-0000000001",
            json!({"id":"invoice-1","snapshot_revision":revision}));
        assert_eq!(handler.handle(&historical).unwrap()["value"]["amount"],125);

        let stale_batch=request("document.batch","a-secure-test-token-0000000001",json!({
            "expected_revision":revision,
            "operations":[{"type":"put","id":"invoice-2","value":{"amount":50}}]
        }));
        assert_eq!(handler.handle(&stale_batch).unwrap_err().code,"CONFLICT");
        let missing=request("document.get","a-secure-test-token-0000000001",json!({"id":"invoice-2"}));
        assert_eq!(handler.handle(&missing).unwrap_err().code,"NOT_FOUND");
        drop(handler);
        drop(server);
        let _=fs::remove_file(&path_a); let _=fs::remove_file(format!("{}.snapshot",path_a.display())); let _=fs::remove_file(format!("{}.lock",path_a.display()));
        let _=fs::remove_file(&path_b); let _=fs::remove_file(format!("{}.snapshot",path_b.display())); let _=fs::remove_file(format!("{}.lock",path_b.display()));
    }
    #[test]
    fn query_count_and_aggregate_operations() {
        let path=temp_path("query");
        let tok_a="a-secure-test-token-0000000001"; let tok_b="b-secure-test-token-0000000002";
        let path_b=temp_path("query-b");
        let cfg=ServerConfig { bind:"127.0.0.1:0".parse().unwrap(), tls:None, max_connections:8, max_requests_per_tenant:4,
            tenants:vec![TenantConfig{id:"tenant_a".into(),token:tok_a.into(),database_path:path.clone()},
                        TenantConfig{id:"tenant_b".into(),token:tok_b.into(),database_path:path_b.clone()}] };
        let server=IdbServer::bind(cfg).unwrap();
        let mut h=IdbHandler{shared:server.shared.clone()};
        let batch=request("document.batch",tok_a,json!({"operations":[
            {"type":"put","id":"don:1","value":{"type":"dime","montant":100}},
            {"type":"put","id":"don:2","value":{"type":"offrande","montant":40}},
            {"type":"put","id":"don:3","value":{"type":"dime","montant":60}},
            {"type":"put","id":"membre:1","value":{"nom":"Awa"}}]}));
        h.handle(&batch).unwrap();
        h.handle(&request("document.put",tok_b,json!({"id":"don:9","value":{"type":"dime","montant":9999}}))).unwrap();

        let q=h.handle(&request("document.query",tok_a,json!({"prefix":"don:","where":[{"field":"type","op":"eq","value":"dime"}],
            "order_by":[{"field":"montant","desc":true}],"limit":1}))).unwrap();
        assert_eq!(q["total"],2);
        assert_eq!(q["documents"].as_array().unwrap().len(),1);
        assert_eq!(q["documents"][0]["id"],"don:1");
        let rev=q["snapshot_revision"].as_u64().unwrap();

        let c=h.handle(&request("document.count",tok_a,json!({}))).unwrap();
        assert_eq!(c["count"],4); // tenant b's document is invisible
        let a=h.handle(&request("document.aggregate",tok_a,json!({"prefix":"don:","group_by":"type",
            "aggregates":[{"fn":"sum","field":"montant","as":"total"},{"fn":"count"}]}))).unwrap();
        assert_eq!(a["groups"][0]["group"]["type"],"dime");
        assert_eq!(a["groups"][0]["values"]["total"],160);
        assert_eq!(a["groups"][1]["values"]["count"],1);

        // later writes are invisible at the earlier snapshot
        h.handle(&request("document.put",tok_a,json!({"id":"don:4","value":{"type":"dime","montant":1}}))).unwrap();
        let old=h.handle(&request("document.count",tok_a,json!({"snapshot_revision":rev}))).unwrap();
        assert_eq!(old["count"],4);
        let now=h.handle(&request("document.count",tok_a,json!({}))).unwrap();
        assert_eq!(now["count"],5);

        assert_eq!(h.handle(&request("document.query",tok_a,json!({"where":[{"field":"x","op":"regex","value":"y"}]}))).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(h.handle(&request("document.query",tok_a,json!({"limit":0}))).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(h.handle(&request("document.count","wrong-token-wrong-token-0000000000",json!({}))).unwrap_err().code,"UNAUTHENTICATED");
        drop(h); drop(server);
        for p in [&path,&path_b] { let _=fs::remove_file(p); let _=fs::remove_file(format!("{}.snapshot",p.display())); let _=fs::remove_file(format!("{}.lock",p.display())); }
    }
    #[test]
    fn intents_relations_iql_and_token_scopes() {
        let path=temp_path("intents");
        let admin="a-secure-test-token-0000000001";
        let config=|path:&PathBuf| ServerConfig { bind:"127.0.0.1:0".parse().unwrap(), tls:None, max_connections:8, max_requests_per_tenant:4,
            tenants:vec![TenantConfig{id:"tenant_a".into(),token:admin.into(),database_path:path.clone()}] };
        let server=IdbServer::bind(config(&path)).unwrap();
        let mut h=IdbHandler{shared:server.shared.clone()};
        let mut h2=IdbHandler{shared:server.shared.clone()};
        let mut call=|op:&str, tok:&str, p:Value| h.handle(&request(op,tok,p));
        let intent=|id:&str, priority:u64| json!({"id":id,"domain":"users","target":"T","goal":format!("goal {id}"),"priority":priority});

        let hello=call("protocol.hello",admin,json!({})).unwrap();
        assert_eq!(hello["protocol"],"IQLP/1");
        assert!(hello["operations"].as_array().unwrap().iter().any(|o| o.as_str()==Some("intent.query")));
        assert_eq!(hello["scope"],"admin");

        assert_eq!(call("intent.create",admin,json!({"intent":intent("a",90)})).unwrap()["revision"],1);
        call("intent.create",admin,json!({"intent":intent("b",40)})).unwrap();
        assert_eq!(call("intent.create",admin,json!({"intent":intent("a",10)})).unwrap_err().code,"CONFLICT");
        assert_eq!(call("intent.create",admin,json!({"intent":intent("z",101)})).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(call("intent.get",admin,json!({"intent_id":"a"})).unwrap()["goal"],"goal a");
        assert_eq!(call("intent.get",admin,json!({"intent_id":"nope"})).unwrap_err().code,"NOT_FOUND");

        let mut changed=intent("a",95); changed["goal"]=json!("changed");
        let updated=call("intent.update",admin,json!({"intent":changed.clone(),"expected_revision":1})).unwrap();
        assert_eq!((updated["revision"].as_u64().unwrap(),updated["goal"].as_str().unwrap()),(2,"changed"));
        assert_eq!(call("intent.update",admin,json!({"intent":changed,"expected_revision":1})).unwrap_err().code,"CONFLICT");
        assert_eq!(call("intent.update",admin,json!({"intent":intent("ghost",1),"expected_revision":1})).unwrap_err().code,"NOT_FOUND");

        let list=call("intent.list",admin,json!({"domain":"users","limit":1})).unwrap();
        assert_eq!((list["total"].as_u64().unwrap(),list["intents"][0]["id"].as_str().unwrap()),(2,"a"));
        assert_eq!(call("intent.list",admin,json!({"limit":0})).unwrap_err().code,"INVALID_ARGUMENT");

        let relation=json!({"source_id":"a","relation_type":"DEPENDS_ON","target_id":"b","weight":0.5});
        assert_eq!(call("relation.create",admin,relation.clone()).unwrap()["weight"],0.5);
        assert_eq!(call("relation.create",admin,relation).unwrap_err().code,"CONFLICT");
        assert_eq!(call("relation.create",admin,json!({"source_id":"a","relation_type":"DEPENDS_ON","target_id":"missing"})).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(call("relation.list",admin,json!({"intent_id":"b"})).unwrap()["relations"].as_array().unwrap().len(),1);

        let query=call("intent.query",admin,json!({"statement":"FIND INTENTS WHERE id = 'a' FOLLOW RELATION DEPENDS_ON"})).unwrap();
        assert_eq!(query["roots"][0]["id"],"a");
        assert_eq!(query["related"][0]["id"],"b");
        assert_eq!(query["plan"]["returned_related"],1);
        let plan=call("intent.query",admin,json!({"statement":"FIND INTENTS LIMIT 3","explain":true})).unwrap();
        assert_eq!(plan["plan"]["limit"],3);
        assert_eq!(call("intent.query",admin,json!({"statement":"SELECT 1"})).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(call("intent.explain",admin,json!({"intent_id":"a"})).unwrap()["explanation"]["outgoing"].as_array().unwrap().len(),1);

        let status=call("runtime.status",admin,json!({})).unwrap();
        assert_eq!((status["counts"]["intents"].as_u64().unwrap(),status["counts"]["relations"].as_u64().unwrap()),(2,1));
        assert_eq!(call("idb.integrity",admin,json!({})).unwrap()["ok"],true);

        // deleting an intent removes the relations that touch it
        assert_eq!(call("intent.delete",admin,json!({"intent_id":"b"})).unwrap()["deleted"],true);
        assert_eq!(call("intent.delete",admin,json!({"intent_id":"b"})).unwrap_err().code,"NOT_FOUND");
        assert_eq!(call("relation.list",admin,json!({})).unwrap()["relations"].as_array().unwrap().len(),0);
        assert_eq!(call("idb.integrity",admin,json!({})).unwrap()["ok"],true);

        // reserved ids are unreachable through document.*
        assert_eq!(call("document.put",admin,json!({"id":"_sys:token:evil","value":{}})).unwrap_err().code,"FORBIDDEN");
        assert_eq!(call("document.get",admin,json!({"id":"_sys:token:evil"})).unwrap_err().code,"FORBIDDEN");

        // named tokens with scopes
        let reader=call("token.create",admin,json!({"name":"reader","scope":"read"})).unwrap()["token"].as_str().unwrap().to_owned();
        let writer=call("token.create",admin,json!({"name":"writer","scope":"write","expires_days":30})).unwrap()["token"].as_str().unwrap().to_owned();
        assert_eq!(call("token.create",admin,json!({"name":"reader"})).unwrap_err().code,"CONFLICT");
        assert_eq!(call("token.create",admin,json!({"name":"bad name"})).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(call("token.create",admin,json!({"name":"x","scope":"root"})).unwrap_err().code,"INVALID_ARGUMENT");
        assert_eq!(call("intent.get",&reader,json!({"intent_id":"a"})).unwrap()["id"],"a");
        assert_eq!(call("intent.create",&reader,json!({"intent":intent("r",1)})).unwrap_err().code,"FORBIDDEN");
        assert_eq!(call("token.list",&reader,json!({})).unwrap_err().code,"FORBIDDEN");
        call("intent.create",&writer,json!({"intent":intent("w",1)})).unwrap();
        assert_eq!(call("token.create",&writer,json!({"name":"y"})).unwrap_err().code,"FORBIDDEN");
        let listed=call("token.list",admin,json!({})).unwrap();
        assert_eq!(listed["tokens"].as_array().unwrap().len(),2);
        assert!(listed["tokens"][0].get("hash").is_none());

        // the Python-style envelope carries the bearer in `auth`
        let mut enveloped=request("intent.get","",json!({"intent_id":"a"}));
        enveloped.auth=json!({"bearer":reader.clone()});
        assert_eq!(h2.handle(&enveloped).unwrap()["id"],"a");

        assert_eq!(call("token.revoke",admin,json!({"name":"reader"})).unwrap()["revoked"],true);
        assert_eq!(call("intent.get",&reader,json!({"intent_id":"a"})).unwrap_err().code,"UNAUTHENTICATED");
        assert_eq!(call("token.revoke",admin,json!({"name":"nobody"})).unwrap_err().code,"NOT_FOUND");
        assert_eq!(call("nope.op",admin,json!({})).unwrap_err().code,"UNKNOWN_OPERATION");
        assert_eq!(call("intent.get","wrong-token-wrong-token-0000000000",json!({"intent_id":"a"})).unwrap_err().code,"UNAUTHENTICATED");
        drop(h); drop(h2); drop(server);

        // tokens and their revocation survive a restart
        let server=IdbServer::bind(config(&path)).unwrap();
        let mut h=IdbHandler{shared:server.shared.clone()};
        assert_eq!(h.handle(&request("intent.get",&writer,json!({"intent_id":"w"}))).unwrap()["id"],"w");
        assert_eq!(h.handle(&request("intent.get",&reader,json!({"intent_id":"a"}))).unwrap_err().code,"UNAUTHENTICATED");
        drop(h); drop(server);
        let _=fs::remove_file(&path); let _=fs::remove_file(format!("{}.snapshot",path.display())); let _=fs::remove_file(format!("{}.lock",path.display()));
    }
    #[test]
    fn rejects_short_tokens_and_zero_limits() {
        let cfg=ServerConfig { bind:"127.0.0.1:0".parse().unwrap(), tls:None, max_connections:0, max_requests_per_tenant:1,
            tenants:vec![TenantConfig{id:"tenant".into(),token:"short".into(),database_path:temp_path("invalid")}] };
        assert!(IdbServer::bind(cfg).is_err());
    }
}
