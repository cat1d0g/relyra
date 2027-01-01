//! Separate submit-only local bridge. No owner, dispatch, MCP or guest verbs.
use super::*;

pub(super) async fn handler(
    owner: Arc<Owner>,
    bridge: Arc<crate::skills_bridge::Bridge>,
    peer: u32,
    req: Request<Incoming>,
) -> Reply {
    const LIMIT: usize = 40_960;
    let h = req.headers();
    let exact = |name| h.get_all(name).iter().count() == 1;
    let get = |name| h.get(name).map(HeaderValue::as_bytes);
    if req.method() != hyper::Method::POST
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !req
            .uri()
            .path_and_query()
            .is_some_and(|p| p.as_str() == "/api/shell-proposals")
        || ![
            "host",
            "content-type",
            "content-length",
            "x-lyra-shell-proposal",
        ]
        .iter()
        .all(|&k| exact(k))
        || get("host") != Some(b"localhost".as_slice())
        || get("content-type") != Some(b"application/json".as_slice())
        || [
            "origin",
            "x-lyra-owner",
            "x-lyra-token",
            "x-lyra-skills",
            "x-lyra-mcp",
            "x-lyra-dispatch",
            "x-lyra-shell",
        ]
        .iter()
        .any(|k| h.contains_key(*k))
        || h.contains_key(header::TRANSFER_ENCODING)
    {
        return error(403, "Host Shell proposal request denied");
    }
    let supplied = get("x-lyra-shell-proposal").unwrap_or_default().to_vec();
    if bridge.authorize_shell_proposal(&supplied, peer).is_err() {
        return error(403, "Host Shell proposal request denied");
    }
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= LIMIT) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(15),
        Limited::new(req.into_body(), LIMIT).collect(),
    )
    .await
    {
        Ok(Ok(v)) => v.to_bytes(),
        _ => return error(400, "Invalid body length"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Invalid body length");
    }
    let data = match crate::strict_json::parse(&bytes)
        .map_err(|_| Error::Invalid)
        .and_then(crate::owner::shell_proposal::Submit::parse)
    {
        Ok(v) => v,
        Err(_) => return error(400, "Invalid Host Shell proposal"),
    };
    match tokio::task::spawn_blocking(move || {
        let mut local = owner.lock()?;
        let permit = bridge.authorize_shell_proposal(&supplied, peer)?;
        local.shell_proposal_submit(data, permit)
    })
    .await
    {
        Ok(Ok(v)) => json_reply(200, v),
        Ok(Err(e)) => error(e.http_status(), "Host Shell proposal unavailable"),
        Err(_) => error(503, "Host Shell proposal unavailable"),
    }
}
