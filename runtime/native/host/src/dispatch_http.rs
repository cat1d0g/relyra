//! Narrow authenticated local handoff bridge; no model/worker execution.
use super::*;

pub(super) async fn handler(
    owner: Arc<Owner>,
    bridge: Arc<crate::skills_bridge::Bridge>,
    peer: u32,
    req: Request<Incoming>,
) -> Reply {
    use crate::skills_bridge::BODY_LIMIT;
    let h = req.headers();
    let exact = |name| h.get_all(name).iter().count() == 1;
    let get = |name| h.get(name).map(HeaderValue::as_bytes);
    if req.method() != hyper::Method::POST
        || req.uri().scheme().is_some()
        || req.uri().authority().is_some()
        || !req
            .uri()
            .path_and_query()
            .is_some_and(|p| p.as_str() == "/api/dispatch-queue")
        || !["host", "content-type", "content-length", "x-lyra-dispatch"]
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
            "x-lyra-shell",
            "x-lyra-shell-proposal",
        ]
        .iter()
        .any(|k| h.contains_key(*k))
        || h.contains_key(header::TRANSFER_ENCODING)
    {
        return error(403, "Dispatch handoff request denied");
    }
    let supplied = get("x-lyra-dispatch").unwrap_or_default().to_vec();
    if bridge.authorize_dispatch(&supplied, peer).is_err() {
        return error(403, "Dispatch handoff request denied");
    }
    let size = h
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if !size.is_some_and(|n| n > 0 && n <= BODY_LIMIT) {
        return error(400, "Invalid body length");
    }
    let bytes = match timeout(
        Duration::from_secs(15),
        Limited::new(req.into_body(), BODY_LIMIT).collect(),
    )
    .await
    {
        Ok(Ok(value)) => value.to_bytes(),
        _ => return error(400, "Invalid body length"),
    };
    if Some(bytes.len()) != size {
        return error(400, "Invalid body length");
    }
    let data = match crate::strict_json::parse(&bytes)
        .map_err(|_| Error::Invalid)
        .and_then(crate::owner::clean_dispatch::Operation::parse)
    {
        Ok(v) => v,
        Err(_) => return error(400, "Invalid dispatch handoff operation"),
    };
    match tokio::task::spawn_blocking(move || {
        let mut local = owner.lock()?;
        let permit = bridge.authorize_dispatch(&supplied, peer)?;
        local.dispatch_handoff(data, permit)
    })
    .await
    {
        Ok(Ok(value)) => json_reply(200, value),
        Ok(Err(Error::DispatchCapacity { active, limit })) => json_reply(
            409,
            json!({"error":"Dispatch active capacity reached","active":active,"limit":limit}),
        ),
        Ok(Err(e)) => error(e.http_status(), "Dispatch handoff operation unavailable"),
        Err(_) => error(503, "Dispatch handoff operation unavailable"),
    }
}
