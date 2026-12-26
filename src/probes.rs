// Only the endpoint is sent to configured nodes. Stream names and query credentials stay local.
use super::*;
use std::collections::BTreeMap;
pub type Nodes = BTreeMap<String, String>;
// Both imported and remote reports may carry unrelated fields. Copy only
// validated diagnostic states into evidence and subsequent probe reports.
pub fn observation(role: &str, data: &Value) -> Option<Value> {
    let state = |v: &Value| {
        matches!(
            v.as_str(),
            Some("OPEN" | "FILTERED" | "CLOSED" | "UNREACHABLE")
        )
    };
    match role {
        "subnet_probe" | "public_probe" if state(data) => Some(data.clone()),
        "server_agent"
            if state(&data["loopback"])
                && state(&data["lan"])
                && matches!(
                    data["listener"].as_str(),
                    Some("none" | "loopback" | "bound")
                ) =>
        {
            Some(json!({
                "listener":data["listener"],
                "loopback":data["loopback"],
                "lan":data["lan"]
            }))
        }
        _ => None,
    }
}
async fn request(role: &str, url: &str, target: &str) -> Option<Value> {
    if !matches!(role, "subnet_probe" | "public_probe" | "server_agent") {
        return None;
    }
    let token = std::env::var(format!("RTMP_{}_TOKEN", role.to_ascii_uppercase())).ok()?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let base = format!("{}/v1/diagnose", url.trim_end_matches('/'));
    let response = client
        .post(&base)
        .bearer_auth(&token)
        .header(
            "Idempotency-Key",
            format!("{:032x}", rand::random::<u128>()),
        )
        .json(&json!({"push_url":target,"options":{"dry_run":true}}))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let task = response.json::<Value>().await.ok()?;
    let id = task["task_id"].as_str()?;
    if !id.starts_with("diag_") || !id[5..].bytes().all(|x| x.is_ascii_hexdigit()) {
        return None;
    }
    loop {
        tokio::time::sleep(sec(2)).await;
        let status = client
            .get(format!("{base}/{id}"))
            .bearer_auth(&token)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json::<Value>()
            .await
            .ok()?;
        if matches!(status["status"].as_str(), Some("RUNNING" | "PENDING")) {
            continue;
        }
        let p = &status["result"]["probe_result"];
        let t = parse(target).ok()?;
        if p["target"] != format!("{}:{}", t.host, t.port) {
            return None;
        }
        return observation(role, &p[role]);
    }
}
pub async fn collect(nodes: &Nodes, t: &Target) -> Vec<(String, Option<Value>)> {
    let host = if t.host.contains(':') {
        format!("[{}]", t.host)
    } else {
        t.host.clone()
    };
    let target = format!(
        "{}://{host}:{}/diag/check",
        if t.secure { "rtmps" } else { "rtmp" },
        t.port
    );
    futures::future::join_all(nodes.iter().map(|(role, node)| {
        let target = &target;
        async move {
            (
                role.clone(),
                timeout(sec(17), request(role, node, target))
                    .await
                    .ok()
                    .flatten(),
            )
        }
    }))
    .await
}
