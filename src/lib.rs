use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::{timeout, Duration};
use url::Url;
pub mod api;
#[cfg(feature = "embedded-media")]
mod bundled_media;
pub mod logbook;
pub mod media;
mod net;
mod probes;
mod resolver;
mod route;
type Code = &'static str;
fn sec(n: u64) -> Duration {
    Duration::from_secs(n)
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub push_url: String,
    pub stream_key: Option<String>,
    pub trace: String,
    pub mtr: bool,
    pub rdns: bool,
    pub online_geo: bool,
    pub mmdb: Option<String>,
    pub resolver: Option<String>,
    pub nexttrace_path: String,
    pub trace_index: usize,
    pub mode: String,
    pub input: Option<String>,
    pub input_type: String,
    pub test_url: Option<String>,
    pub test_stream: Option<String>,
    pub allow_push_original: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub no_push: bool,
    pub global_timeout: u64,
    pub dns_timeout: u64,
    pub tcp_timeout: u64,
    pub max_ips: usize,
    pub handshake_timeout: u64,
    pub push_duration: u64,
    pub push_timeout: u64,
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
    pub max_log_bytes: usize,
    pub auth_profile: String,
    pub tx_time_format: String,
    pub clock_skew_seconds: i64,
    pub max_width: u64,
    pub max_height: u64,
    pub max_bitrate: u64,
    pub warn_no_audio: bool,
    pub server_api_url: Option<String>,
    pub lan_ip: Option<std::net::IpAddr>,
    pub probes: Value,
    pub probe_node: probes::Nodes,
    #[serde(skip)]
    pub pin: Option<std::net::IpAddr>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            push_url: String::new(),
            stream_key: None,
            trace: String::new(),
            mtr: false,
            rdns: false,
            online_geo: false,
            mmdb: None,
            resolver: None,
            nexttrace_path: "nexttrace".into(),
            trace_index: 1,
            mode: "client".into(),
            input: None,
            input_type: "file".into(),
            test_url: None,
            test_stream: None,
            allow_push_original: false,
            yes: false,
            dry_run: false,
            no_push: false,
            global_timeout: 40,
            dns_timeout: 2,
            tcp_timeout: 5,
            max_ips: 4,
            handshake_timeout: 5,
            push_duration: 8,
            push_timeout: 20,
            ffmpeg_path: "ffmpeg".into(),
            ffprobe_path: "ffprobe".into(),
            max_log_bytes: 65536,
            auth_profile: "auto".into(),
            tx_time_format: "auto".into(),
            clock_skew_seconds: 300,
            max_width: u64::MAX,
            max_height: u64::MAX,
            max_bitrate: u64::MAX,
            warn_no_audio: true,
            server_api_url: None,
            lan_ip: None,
            probes: json!({}),
            probe_node: Default::default(),
            pin: None,
        }
    }
}
impl Options {
    pub fn wants_push(&self) -> bool {
        !self.dry_run
            && !self.no_push
            && (self.test_url.is_some() || self.test_stream.is_some() || self.allow_push_original)
    }
}
struct Target {
    host: String,
    port: u16,
    secure: bool,
    stream: String,
    raw: String,
    masked: String,
    publish: Option<SplitPublish>,
}
// OBS passes the server URL to RTMP_SetupURL and the key to RTMP_AddStream.
// Keep these separate even when both contain query parameters.
struct SplitPublish {
    tc_url: String,
    app: String,
    playpath: String,
}
impl Target {
    fn display_stream(&self) -> &str {
        if self.publish.is_some() {
            "***"
        } else {
            &self.stream
        }
    }
}
fn parse(s: &str) -> Result<Target, Code> {
    let target = parse_endpoint(s)?;
    if target.stream.is_empty() {
        return Err("URL_INVALID");
    }
    Ok(target)
}
fn parse_endpoint(s: &str) -> Result<Target, Code> {
    let bad = "URL_INVALID";
    if s.chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || !s.starts_with("rtmp://") && !s.starts_with("rtmps://")
    {
        return Err(bad);
    }
    let u = Url::parse(s).map_err(|_| bad)?;
    let host = u.host_str().ok_or(bad)?.trim_matches(['[', ']']).to_owned();
    let stream = if u.path().split('/').filter(|p| !p.is_empty()).count() >= 2 {
        u.path().rsplit('/').next().unwrap_or_default().to_owned()
    } else {
        String::new()
    };
    if !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || u.port() == Some(0)
        || host.is_empty()
    {
        return Err(bad);
    }
    let secure = u.scheme() == "rtmps";
    let mut masked = u.clone();
    if u.query().is_some() {
        masked.set_query(Some("***"))
    }
    Ok(Target {
        host,
        port: u.port().unwrap_or(if secure { 443 } else { 1935 }),
        secure,
        stream,
        raw: s.into(),
        masked: masked.to_string(),
        publish: None,
    })
}
// Keep signed paths and query bytes unchanged. Only local clients accept a bare host.
fn local_target(address: &str, key: Option<&str>) -> Result<Target, Code> {
    let address = address.trim();
    let path = address.split('?').next().unwrap_or_default();
    let raw = if path.contains("://") {
        address.to_string()
    } else {
        format!("rtmp://{address}")
    };
    let base = parse_endpoint(&raw)?;
    let Some(key) = key.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base);
    };
    let (prefix, query) = raw.split_once('?').unwrap_or((&raw, ""));
    let (tail, params) = key.split_once('?').unwrap_or((key, ""));
    let tail = tail.trim_start_matches('/');
    if tail.is_empty()
        || tail.contains("://")
        || tail.contains('#')
        || tail.split('/').any(|part| {
            let p = part.to_ascii_lowercase().replace("%2e", ".");
            matches!(p.as_str(), "" | "." | "..")
        })
    {
        return Err("URL_INVALID");
    }
    let server = prefix.trim_end_matches('/');
    let (scheme, rest) = server.split_once("://").ok_or("URL_INVALID")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let origin = format!("{scheme}://{authority}");
    let (app, stream) = if path.is_empty() {
        tail.split_once('/').unwrap_or(("live", tail))
    } else {
        (path, tail)
    };
    // Use a combined URL only for the existing path and expiry prechecks.
    let mut joined = format!("{origin}/{app}/{stream}");
    for value in [query, params].into_iter().filter(|v| !v.is_empty()) {
        joined.push(if joined.contains('?') { '&' } else { '?' });
        joined.push_str(value)
    }
    let mut t = parse(&joined)?;
    let mut masked = Url::parse(&joined).map_err(|_| "URL_INVALID")?;
    masked.set_path("/***");
    if masked.query().is_some() {
        masked.set_query(Some("***"))
    }
    t.masked = masked.to_string();
    let app = if query.is_empty() {
        app.to_owned()
    } else {
        format!("{app}?{query}")
    };
    let key = if params.is_empty() {
        stream.to_owned()
    } else {
        format!("{stream}?{params}")
    };
    // Like OBS's RTMP_ParsePlaypath, decode once, leaving literal '+' intact.
    let playpath = percent_encoding::percent_decode_str(&key)
        .decode_utf8()
        .map_err(|_| "URL_INVALID")?
        .into_owned();
    if playpath.chars().any(char::is_control) {
        return Err("URL_INVALID");
    }
    t.publish = Some(SplitPublish {
        tc_url: format!("{origin}/{app}"),
        app,
        playpath,
    });
    Ok(t)
}
fn target(o: &Options) -> Result<Target, Code> {
    let original = local_target(&o.push_url, o.stream_key.as_deref())?;
    let t = match (&o.test_url, &o.test_stream) {
        (Some(s), None) => parse(s)?,
        (None, Some(name))
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                && name != "."
                && name != ".." =>
        {
            if original.stream.is_empty() {
                return Err("URL_INVALID");
            }
            let key = o
                .stream_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let source = key.unwrap_or(&original.raw);
            let (path, q) = source.split_at(source.find('?').unwrap_or(source.len()));
            let start = path.rfind('/').map_or(0, |i| i + 1);
            let replacement = format!("{}{name}{q}", &path[..start]);
            if key.is_some() {
                local_target(&o.push_url, Some(&replacement))?
            } else {
                parse(&replacement)?
            }
        }
        (None, None) => return Ok(original),
        _ => return Err("URL_INVALID"),
    };
    let decode = |s: &str| {
        url::form_urlencoded::parse(format!("s={s}").as_bytes())
            .next()
            .unwrap()
            .1
            .to_string()
    };
    if decode(&original.stream) == decode(&t.stream) && !o.allow_push_original && o.wants_push() {
        return Err("URL_INVALID");
    }
    Ok(t)
}
fn auth(t: &Target, o: &Options) -> Result<String, Code> {
    let u = Url::parse(&t.raw).map_err(|_| "URL_INVALID")?;
    let params: std::collections::HashMap<_, _> = u.query_pairs().collect();
    let tx = params.get("txTime");
    if o.auth_profile == "tencent" || tx.is_some() || params.contains_key("txSecret") {
        if params.get("txSecret").is_none_or(|x| x.is_empty()) || tx.is_none() {
            return Err("AUTH_PARAM_MISSING");
        }
    } else if o.auth_profile != "auto"
        && !params
            .get(o.auth_profile.as_str())
            .is_some_and(|v| !v.is_empty())
    {
        return Err("AUTH_PARAM_MISSING");
    }
    if let Some(s) = tx.or_else(|| params.get("expires")) {
        let expiry = match o.tx_time_format.as_str() {
            "iso8601" => chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|x| x.timestamp()),
            "hex" => i64::from_str_radix(s, 16).ok(),
            "decimal" => s.parse().ok(),
            _ if s.contains('T') => chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|x| x.timestamp()),
            _ if tx.is_some() && s.len() == 8 || s.bytes().any(|b| b.is_ascii_alphabetic()) => {
                i64::from_str_radix(s, 16).ok()
            }
            _ => s.parse().ok(),
        }
        .ok_or("AUTH_PARAM_MISSING")?;
        let left = expiry.saturating_sub(chrono::Utc::now().timestamp());
        if left < -o.clock_skew_seconds.max(0) {
            return Err("AUTH_EXPIRED");
        }
        return Ok(format!("按本机时钟剩余 {left} 秒，未验证签名真伪"));
    }
    Ok("地址格式通过，未验证签名真伪".into())
}

pub fn registry() -> Value {
    serde_json::from_str(include_str!("../codes.json")).unwrap()
}
struct Report {
    v: Value,
    probes: Value,
}
const STAGES: [&str; 6] = ["A", "B", "C", "D", "E", "F"];
impl Report {
    fn ev(&mut self, e: Value) {
        self.v["evidence"].as_array_mut().unwrap().push(e)
    }
    fn check(&mut self, s: &str, status: &str, c: Option<Code>, d: impl Into<String>) {
        if status != "SKIP" {
            logbook::stage(s, status, c)
        }
        let i = STAGES.iter().position(|x| *x == s).unwrap_or(0);
        self.v["checks"][i] = json!({"stage":s,"name":(["precheck","network","handshake","push","media","server"][i]),"status":status,"code":c,"detail":d.into()})
    }
    fn pass(&mut self, s: &str, d: impl Into<String>) {
        self.check(s, "PASS", None, d)
    }
    fn warn(&mut self, c: Code) {
        let a = self.v["warning_codes"].as_array_mut().unwrap();
        if !a.contains(&json!(c)) {
            a.push(json!(c))
        }
    }
    fn issue(&mut self, c: Code) {
        logbook::event(c, None);
        let reg = registry();
        let item = &reg[c];
        if item["severity"] == "warning" {
            self.warn(c);
            return;
        }
        let stage = item["stage"].as_str().unwrap_or("global");
        if stage != "global"
            && !self.v["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["stage"] == stage && e["status"] == "FAIL")
        {
            self.check(stage, "FAIL", Some(c), item["advice"].as_str().unwrap())
        }
        let a = self.v["failure_codes"].as_array_mut().unwrap();
        if !a.contains(&json!(c)) {
            a.push(json!(c))
        }
    }
    fn finish(mut self) -> Value {
        let reg = registry();
        let v = &mut self.v;
        let a = v["failure_codes"].as_array_mut().unwrap();
        a.sort_by_key(|x| {
            let c = &reg[x.as_str().unwrap()];
            (
                c["stage"].as_str().unwrap().as_bytes()[0],
                c["order"].as_u64().unwrap(),
            )
        });
        let code = a.first().and_then(Value::as_str).unwrap_or("").to_owned();
        let mut skipped: Vec<_> = v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["status"] == "SKIP")
            .map(|x| x["stage"].clone())
            .collect();
        let complete = skipped.is_empty();
        for name in ["server_agent", "subnet_probe", "public_probe"] {
            if self.probes[name].is_null() {
                skipped.push(json!(format!("B.{name}")))
            }
        }
        v["capability"]["skipped_checks"] = json!(skipped);
        let passed = v["checks"][3]["status"] == "PASS";
        let warned = v["warning_codes"] != json!([]);
        let uncertain =
            matches!(code.as_str(), "UNKNOWN" | "DIAG_TIMEOUT") || code.is_empty() && !passed;
        v["overall"] = json!(if uncertain {
            "INCONCLUSIVE"
        } else if !code.is_empty() {
            "FAIL"
        } else if warned {
            "PASS_WITH_WARNINGS"
        } else {
            "PASS"
        });
        v["confidence"] = json!(if uncertain || code.ends_with("UNVERIFIED") || warned {
            "low"
        } else if reg[&code]["confirmed"] == true || complete && passed {
            "high"
        } else {
            "medium"
        });
        if !code.is_empty() {
            v["failure_code"] = json!(code);
            v["failed_stage"] = reg[&code]["stage"].clone();
            v["suggestion"] = reg[&code]["advice"].clone()
        } else {
            v["suggestion"] = json!(if !passed {
                "链路检查通过，尚未发送音视频。验证发布权限需要确认原流推送或使用独立测试流。"
            } else if warned {
                "请查看告警及检查明细。"
            } else {
                "参考流推送成功，请对照业务客户端参数。"
            })
        }
        v["finished_at"] = json!(now());
        self.v
    }
}
async fn chain(
    r: &mut Report,
    o: &Options,
    rules: &media::Rules,
    routes: net::RouteSender,
) -> Result<(), Code> {
    logbook::event("PRECHECK", None);
    let t = target(o)?;
    r.v["push_url"] = json!(t.masked);
    if !t.stream.is_empty() {
        r.v["stream_name"] = json!(t.display_stream());
    }
    let auth_detail = auth(&t, o)?;
    r.pass(
        "A",
        if t.stream.is_empty() {
            format!("仅检查链路 · {}:{}", t.host, t.port)
        } else {
            auth_detail
        },
    );
    let endpoint = format!("{}:{}", t.host, t.port);
    if o.probes["target"] == endpoint {
        for role in ["server_agent", "subnet_probe", "public_probe"] {
            if probes::valid(role, &o.probes[role]) {
                r.probes[role] = o.probes[role].clone();
                r.v["capability"]["roles"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(role))
            }
        }
    }
    if o.mode == "server_agent" {
        if let Some(ip) = o
            .lan_ip
            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        {
            r.probes["server_agent"] = net::local(t.port, ip).await;
        } else {
            r.warn("PROBE_MISSING")
        }
    }
    r.v["probe_template"] =
        json!({"target":endpoint,"server_agent":null,"subnet_probe":null,"public_probe":null});
    r.v["commands"] = json!({"linux":format!("ss -lnt 'sport = :{}'",t.port),"macos":format!("lsof -nP -iTCP:{} -sTCP:LISTEN",t.port),"windows":format!("Get-NetTCPConnection -State Listen -LocalPort {}",t.port)});
    if r.probes != json!({}) {
        r.ev(json!({"stage":"B","type":"comparison","observations":r.probes}))
    }
    logbook::event("NETWORK_START", None);
    let (mut result, remote) = tokio::join!(
        net::run(r, &t, o, routes),
        probes::collect(&o.probe_node, &t)
    );
    for (role, data) in remote {
        if let Some(value) = data {
            r.probes[&role] = value.clone();
            r.ev(json!({"stage":"B","type":"remote_probe","role":role,"observation":value}));
            let roles = r.v["capability"]["roles"].as_array_mut().unwrap();
            if !roles.contains(&json!(role)) {
                roles.push(json!(role))
            }
        } else {
            r.warn("PROBE_MISSING")
        }
    }
    if let Err(
        c @ ("CLOSED_UNVERIFIED" | "NETWORK_BLOCKED_UNVERIFIED" | "PORT_BLOCKED_BY_POLICY"),
    ) = result
    {
        let filtered = r.v["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "tcp_probe")
            .all(|v| v["state"] == "FILTERED");
        result = Err(net::refine(c, &r.probes, filtered));
    }
    if matches!(o.mode.as_str(), "subnet_probe" | "public_probe") {
        let states: Vec<_> = r.v["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "tcp_probe")
            .map(|e| e["state"].clone())
            .collect();
        if let Some(first) = states.first() {
            if states.iter().all(|s| s == first) {
                r.probes[&o.mode] = first.clone()
            }
        }
    }
    r.probes["target"] = json!(endpoint);
    r.v["probe_result"] = r.probes.clone();
    result?;
    if o.wants_push() && o.yes && !t.stream.is_empty() {
        logbook::event("PUSH_START", None);
        if let Err(c) = media::push(r, &t, o, rules).await {
            r.issue(c);
            if c == "UNKNOWN" && r.v["checks"][3]["status"] != "FAIL" {
                r.check(
                    "D",
                    "FAIL",
                    Some(c),
                    "无法准备测试图片，请检查临时目录写入权限",
                )
            }
        }
    } else {
        r.warn("PUSH_NOT_EXECUTED");
        r.check(
            "D",
            "SKIP",
            Some("PUSH_NOT_EXECUTED"),
            if o.dry_run {
                "预检模式，未发起推流"
            } else if o.no_push {
                "已关闭推流，未发起发布请求"
            } else if t.stream.is_empty() {
                "缺少推流码或完整流地址，仅检查链路"
            } else if !o.wants_push() {
                "仅检查链路，未向服务器请求发布"
            } else {
                "尚未确认真实推流，未向服务器请求发布"
            },
        )
    }
    if !t.stream.is_empty() && !o.dry_run && o.mode == "server_agent" {
        if let Some(url) = &o.server_api_url {
            let status = timeout(sec(3), async {
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .ok()?;
                let resp = client
                    .get(url)
                    .bearer_auth(std::env::var("RTMP_SERVER_TOKEN").ok()?)
                    .query(&[("stream", &t.stream)])
                    .send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?;
                if resp.content_length()? > 65536 {
                    return None;
                }
                resp.json::<Value>().await.ok()
            })
            .await
            .ok()
            .flatten();
            if let Some(data) = status.filter(|d| d["active"].is_boolean()) {
                r.ev(json!({"stage":"F","type":"server","active":data["active"],"concurrency":data["concurrency"].as_u64(),"reject_code":data["reject_code"].as_i64()}));
                r.pass("F", "服务端状态已获取")
            } else {
                r.warn("SERVER_DIAG_UNAVAILABLE");
                r.check(
                    "F",
                    "WARN",
                    Some("SERVER_DIAG_UNAVAILABLE"),
                    "诊断接口不可用",
                )
            }
        }
    }
    Ok(())
}
pub async fn diagnose(o: Options, rules: &media::Rules) -> Value {
    let mut r = Report {
        v: json!({"schema_version":"1.1","tool_version":env!("CARGO_PKG_VERSION"),"rules_version":rules.version,"task_id":format!("diag_{:032x}",rand::random::<u128>()),"mode":o.mode,"capability":{"roles":[o.mode]},"push_url":null,"stream_name":null,"input":o.input.as_ref().map(|_|"local file"),"dry_run":o.dry_run,"failure_code":null,"failed_stage":null,"failure_codes":[],"warning_codes":[],"checks":[null,null,null,null,null,null],"evidence":[],"started_at":now(),"side_effects_notice":"未执行推流，无推流业务副作用。"}),
        probes: json!({}),
    };
    for s in STAGES {
        r.check(
            s,
            "SKIP",
            None,
            match s {
                "E" if o.input.is_none() => "未提供业务输入源",
                "F" => "未启用服务端接口",
                _ => "未执行",
            },
        )
    }
    let media = async {
        if let Some(path) = o.input.as_deref().filter(|_| !o.dry_run) {
            return Some(
                timeout(sec(8), media::inspect(&o, path))
                    .await
                    .unwrap_or(Err("DIAG_TIMEOUT")),
            );
        }
        None
    };
    // Trace in parallel with the main chain. An unresponsive router must never
    // delay publish or consume the validity window of a signed stream key.
    let (routes, pending) = tokio::sync::oneshot::channel();
    let mut extra = Vec::new();
    let mut inspected = None;
    let work = async {
        tokio::join!(
            async {
                let res = chain(&mut r, &o, rules, routes).await;
                if let Err(c) = res {
                    r.issue(c)
                }
            },
            async { inspected = media.await },
            async {
                if let Ok(plan) = pending.await {
                    extra = net::supplement(plan, &o).await;
                }
            }
        );
    };
    if o.max_ips == 0
        || o.max_ips > 32
        || o.max_log_bytes > 1048576
        || o.push_duration > 60
        || o.push_duration == 0
        || o.global_timeout > 600
        || [
            o.dns_timeout,
            o.tcp_timeout,
            o.handshake_timeout,
            o.push_timeout,
        ]
        .iter()
        .any(|&v| v > 600)
    {
        drop(work);
        r.issue("UNKNOWN")
    } else if timeout(sec(o.global_timeout), work).await.is_err() {
        r.issue("DIAG_TIMEOUT")
    }
    for e in extra {
        r.ev(e);
    }
    match inspected {
        Some(Ok((data, codes))) => {
            r.ev(json!({"stage":"E","type":"ffprobe","data":data}));
            r.pass("E", "已检查首个视频流和音频流");
            for c in codes {
                r.issue(c)
            }
        }
        Some(Err(c)) => {
            if c == "INPUT_INVALID" {
                r.check("E", "FAIL", Some(c), "无法读取业务输入源或调用 ffprobe");
                r.v["failure_codes"].as_array_mut().unwrap().push(json!(c))
            } else {
                r.issue(c)
            }
        }
        None => {}
    }
    r.finish()
}
pub fn builtin() -> media::Rules {
    media::Rules::parse(include_str!("../rules.json")).unwrap()
}

#[cfg(test)]
mod tests;
