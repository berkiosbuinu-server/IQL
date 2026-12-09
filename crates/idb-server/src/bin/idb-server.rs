use idb_server::{IdbServer, ServerManifest};
use std::{env, fs, process};

fn main() {
    if let Err(error) = run() {
        eprintln!("idb-server: {error}");
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::args().nth(1).ok_or("usage: idb-server <server.json>")?;
    let bytes = fs::read(path)?;
    let manifest: ServerManifest = serde_json::from_slice(&bytes)?;
    let server = IdbServer::bind(manifest.into_config()?)?;
    eprintln!("IDB server listening on {}", server.local_addr()?);
    server.run()?;
    Ok(())
}
