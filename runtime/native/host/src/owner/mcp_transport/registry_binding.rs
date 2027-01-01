// Include inside the existing native mcp_registry.rs only at staged handoff.
// This read-only adapter uses the existing registry decoder and never writes
// a second registry, creates a grant or authorizes a guest request.
pub(crate) fn registered_stdio_snapshot(
    root: &StateRoot,
    server: &str,
    revision: &str,
) -> Result<Value> {
    if !id(server) || !hex(revision, 32) {
        return Err(invalid());
    }
    let state = decode(root.read(PATH)?.as_deref())?;
    let c = state["servers"].get(server).ok_or_else(changed)?;
    if c["enabled"] != true || c["revision"] != revision || c["transport"] != "stdio" {
        return Err(changed());
    }
    config(server, c)?;
    Ok(c.clone())
}
