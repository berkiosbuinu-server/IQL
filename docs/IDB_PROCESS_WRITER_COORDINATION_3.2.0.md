# IDB process-level writer coordination

Each `Database::open` acquires an atomic create-new writer lease adjacent to the database (`<file>.lock` for native `.idb`, `idb.writer.lock` in directory mode). The lease is held for the lifetime of the database owner. A second process attempting to open the same database receives `StoreError::Locked`.

This enforces one writer-owning process at a time. Inside that process, `ConcurrentDatabase` accepts concurrent client submissions through a bounded queue and serializes WAL commits through one actor.

This is not a multi-process shared-writer protocol: other processes must connect to the owning process through an application/server boundary. The lock file is not automatically reclaimed after an unclean crash; inspect the recorded PID and remove the stale lock only after confirming its owner is gone. Do not remove a live owner's lock.
