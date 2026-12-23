use super::*;
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode as Status},
    routing::{get, post},
    Json, Router,
};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::Instant,
};
struct Job {
    key: String,
    id: String,
    start: Instant,
    status: &'static str,
    report: Value,
}
struct Service {
    role: String,
    lan_ip: Option<std::net::IpAddr>,
    token: String,
    host: String,
    ip: Ipv4Addr,
    jobs: Mutex<Vec<Job>>,
    rules: Mutex<Arc<media::Rules>>,
    ttl: u64,
}
type Shared = Arc<Service>;
type Reply = Result<Json<Value>, Status>;
fn auth(s: &Service, h: &HeaderMap) -> Result<(), Status> {
    if h.get("authorization").and_then(|v| v.to_str().ok()) != Some(s.token.as_str()) {
        return Err(Status::UNAUTHORIZED);
    }
    Ok(())
}
fn public(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            ip.octets(),
            [0 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [192, 0 | 88, ..]
                | [198, 18 | 19, ..]
                | [168, 63, 129, 16]
        )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    push_url: String,
    #[serde(default)]
    options: Flags,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Flags {
    dry_run: Option<bool>,
    allow_push_original: Option<bool>,
}
fn view(j: &Job) -> Json<Value> {
    Json(json!({"task_id":j.id,"status":j.status,"result":j.report}))
}
async fn create(State(s): State<Shared>, h: HeaderMap, Json(body): Json<Body>) -> Reply {
    auth(&s, &h)?;
    let key = h
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.trim().is_empty() && s.len() <= 128)
        .ok_or(Status::BAD_REQUEST)?;
    if body.options.allow_push_original == Some(true) || body.options.dry_run == Some(false) {
        return Err(Status::FORBIDDEN);
    }
    let t = parse(&body.push_url).map_err(|_| Status::BAD_REQUEST)?;
    if t.host != s.host || !matches!(t.port, 1935 | 443) {
        return Err(Status::FORBIDDEN);
    }
    let id = format!("diag_{:032x}", rand::random::<u128>());
    let j = Job {
        key: key.into(),
        id: id.clone(),
        start: Instant::now(),
        status: "PENDING",
        report: Value::Null,
    };
    let reply = view(&j);
    {
        let mut jobs = s.jobs.lock().unwrap();
        if let Some(old) = jobs.iter().find(|j| j.key == key) {
            return Ok(view(old));
        }
        let count = |secs| {
            jobs.iter()
                .filter(|j| j.start.elapsed() < sec(secs))
                .count()
        };
        if count(60) >= 6 || count(86400) >= 100 {
            return Err(Status::TOO_MANY_REQUESTS);
        }
        jobs.push(j);
    }
    let o = Options {
        push_url: body.push_url,
        mode: s.role.clone(),
        lan_ip: s.lan_ip,
        dry_run: true,
        pin: Some(s.ip.into()),
        ..Default::default()
    };
    tokio::spawn(async move {
        let update = |state, r| {
            if let Some(j) = s.jobs.lock().unwrap().iter_mut().find(|j| j.id == id) {
                j.status = state;
                j.report = r
            }
        };
        update("RUNNING", Value::Null);
        let rules = s.rules.lock().unwrap().clone();
        let mut r = diagnose(o, &rules).await;
        r["task_id"] = json!(id);
        eprintln!(
            "{} caller=api target=*** task={} overall={} code={}",
            now(),
            id,
            r["overall"],
            r["failure_code"]
        );
        update(
            if r["failure_code"].is_null() {
                "SUCCESS"
            } else {
                "FAILED"
            },
            r,
        )
    });
    Ok(reply)
}
async fn status(State(s): State<Shared>, h: HeaderMap, Path(id): Path<String>) -> Reply {
    auth(&s, &h)?;
    let jobs = s.jobs.lock().unwrap();
    jobs.iter()
        .find(|j| j.id == id)
        .map(view)
        .ok_or(Status::NOT_FOUND)
}
async fn rules(State(s): State<Shared>, h: HeaderMap) -> Reply {
    auth(&s, &h)?;
    Ok(Json(s.rules.lock().unwrap().raw.clone()))
}
async fn audit(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let response = next.run(req).await;
    if !response.status().is_success() {
        eprintln!(
            "{} caller=api target=*** request={:032x} status={}",
            now(),
            rand::random::<u128>(),
            response.status().as_u16()
        );
    }
    response
}
pub async fn serve(path: String) -> std::io::Result<()> {
    let invalid = || {
        std::io::Error::other(
            "需设置 RTMP_TOKEN (至少32字符)、RTMP_HOST 和 RTMP_IPV4 (授权公网地址)",
        )
    };
    let env = |k| std::env::var(k).map_err(|_| invalid());
    let ip = env("RTMP_IPV4")?.parse().map_err(|_| invalid())?;
    let token = env("RTMP_TOKEN")?;
    if !public(ip) || token.len() < 32 {
        return Err(invalid());
    }
    let read = move || {
        std::fs::read_to_string(format!("{path}.active"))
            .or_else(|_| std::fs::read_to_string(&path))
            .ok()
    };
    let mut last = read();
    let role = env("RTMP_ROLE").unwrap_or_else(|_| "client".into());
    if !matches!(
        role.as_str(),
        "client" | "subnet_probe" | "public_probe" | "server_agent"
    ) {
        return Err(invalid());
    }
    let lan_ip = env("RTMP_LAN_IP").ok().and_then(|s| s.parse().ok());
    let s = Arc::new(Service {
        role,
        lan_ip,
        token: format!("Bearer {token}"),
        host: env("RTMP_HOST")?,
        ip,
        jobs: Mutex::new(vec![]),
        ttl: env("RTMP_TTL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(86400u64)
            .clamp(60, 604800),
        rules: Mutex::new(Arc::new(
            last.as_deref()
                .and_then(media::Rules::parse)
                .unwrap_or_else(builtin),
        )),
    });
    let state = s.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(sec(2)).await;
            let next = read();
            if next != last {
                if let Some(valid) = next.as_deref().and_then(media::Rules::parse) {
                    *state.rules.lock().unwrap() = Arc::new(valid)
                }
                last = next;
            }
            let mut jobs = state.jobs.lock().unwrap();
            for j in jobs.iter_mut() {
                if j.start.elapsed() >= sec(state.ttl) {
                    j.status = "EXPIRED";
                    j.report = Value::Null
                }
            }
            jobs.retain(|j| j.start.elapsed() < sec((state.ttl + 3600).max(86400)));
        }
    });
    let app = Router::new()
        .route("/v1/diagnose", post(create))
        .route("/v1/diagnose/{id}", get(status))
        .route("/v1/rules", get(rules))
        .layer(DefaultBodyLimit::max(8192))
        .layer(axum::middleware::from_fn(audit))
        .with_state(s);
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:8787").await?, app).await
}
#[test]
fn denied() {
    for ip in [
        "127.0.0.1",
        "10.0.0.2",
        "169.254.169.254",
        "100.100.100.200",
        "172.18.1.2",
        "192.168.1.2",
        "0.0.0.0",
        "255.255.255.255",
    ] {
        assert!(!public(ip.parse().unwrap()))
    }
}

#[tokio::test]
async fn boundary_and_idempotency() {
    let state = Arc::new(Service {
        role: "client".into(),
        lan_ip: None,
        token: "Bearer test".into(),
        host: "127.0.0.1".into(),
        ip: Ipv4Addr::new(8, 8, 8, 8),
        jobs: Mutex::new(vec![]),
        rules: Mutex::new(Arc::new(builtin())),
        ttl: 60,
    });
    let submit = |headers: HeaderMap, url: &str| {
        create(
            State(state.clone()),
            headers,
            Json(Body {
                push_url: url.into(),
                options: Flags::default(),
            }),
        )
    };
    let mut h = HeaderMap::new();
    let url = "rtmp://127.0.0.1/live/test?sign=hidden";
    assert_eq!(
        submit(h.clone(), url).await.unwrap_err(),
        Status::UNAUTHORIZED
    );
    h.insert("authorization", "Bearer test".parse().unwrap());
    assert_eq!(
        submit(h.clone(), url).await.unwrap_err(),
        Status::BAD_REQUEST
    );
    h.insert("idempotency-key", "first".parse().unwrap());
    assert_eq!(
        submit(h.clone(), "rtmp://unapproved/live/s")
            .await
            .unwrap_err(),
        Status::FORBIDDEN
    );
    assert_eq!(
        submit(h.clone(), "rtmp://127.0.0.1:9999/live/s")
            .await
            .unwrap_err(),
        Status::FORBIDDEN
    );
    let id = submit(h.clone(), url).await.unwrap().0["task_id"].clone();
    assert_eq!(submit(h.clone(), url).await.unwrap().0["task_id"], id);
    for i in 1..6 {
        h.insert("idempotency-key", i.to_string().parse().unwrap());
        assert!(submit(h.clone(), url).await.is_ok());
    }
    h.insert("idempotency-key", "limit".parse().unwrap());
    assert_eq!(submit(h, url).await.unwrap_err(), Status::TOO_MANY_REQUESTS);
    let r = diagnose(
        Options {
            push_url: url.into(),
            pin: Some(state.ip.into()),
            ..Default::default()
        },
        &builtin(),
    )
    .await;
    assert_eq!(r["failure_code"], "TARGET_DENIED");
    assert!(!r.to_string().contains("hidden"));
}
