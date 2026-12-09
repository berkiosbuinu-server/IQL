# IDB multi-tenant namespaces and admission control (1.6.0)

## Tenant-safe keys

`TenantId` validates a bounded ASCII identifier. `TenantScope` builds a versioned,
length-prefixed document key (`t1:<tenant-length>:<tenant>:<document-id>`) and
refuses to resolve keys belonging to another tenant. The length prefix avoids
ambiguous parsing when tenant IDs or document IDs contain separators.

The authenticated server identity must determine the `TenantScope`. Never trust
a tenant ID supplied only in a request body, query string, or client-controlled
header. Apply the scope to every read, write, delete, index lookup, export,
background job, and administrative operation. This release supplies the
namespace primitive; it does not yet rewrite the existing `Database` API to
make tenant scoping impossible to bypass.

## Admission control

`AdmissionController` provides thread-safe in-process limits for total active
sessions/requests and active sessions per tenant. `acquire` returns an RAII
`AdmissionPermit`; dropping it releases the slot. This is intended for a future
server/gateway integration and is not a network server or distributed limiter.
For multiple server processes, enforce the global limit at a gateway or shared
coordination service.

## Production boundary

Version 1.6.0 is production-oriented groundwork, not a production certification.
The existing IDB `Database` remains a single-writer handle and its process lease
is not a multi-reader concurrency protocol. The current B-Tree still rebuilds
from an in-memory ordered map on mutation. No benchmark in this package proves
capacity for thousands of simultaneous users, thousands of tenants, or millions
of documents. Those targets require the server layer, fully enforced tenant
scoping, transactional WAL/index integration, load/soak and crash-recovery tests,
backup/restore drills, observability, and measured hardware-specific capacity.
