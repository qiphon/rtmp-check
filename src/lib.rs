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
mod publish;
mod resolver;
mod route;
mod target;
#[cfg(test)]
use target::local_target;
use target::{auth, parse, target, SplitPublish, Target};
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
    pub stability: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub reconnect: bool,
    pub bind_ip: Option<std::net::IpAddr>,
    pub ip_family: String,
    pub username: Option<String>,
    pub password: Option<String>,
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
            stability: false,
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 3000,
            reconnect: false,
            bind_ip: None,
            ip_family: "auto".into(),
            username: None,
            password: None,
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
    fn valid_publish_settings(&self) -> bool {
        matches!(self.ip_family.as_str(), "auto" | "ipv4" | "ipv6")
            && self.bind_ip.is_none_or(|ip| self.accepts(ip))
            && self.username.is_some() == self.password.is_some()
            && !self.username.as_ref().is_some_and(|s| s.trim().is_empty())
            && !self.password.as_ref().is_some_and(String::is_empty)
            && !(self.allow_push_original
                && (self.test_url.is_some() || self.test_stream.is_some()))
            && (!self.reconnect || self.stability)
            && (!self.stability
                || (!self.allow_push_original
                    && (self.test_url.is_some() || self.test_stream.is_some())
                    && matches!((self.width, self.height), (1280, 720) | (1920, 1080))
                    && matches!(self.fps, 30 | 60)
                    && (500..=12000).contains(&self.bitrate_kbps)
                    && (5..=60).contains(&self.push_duration)))
    }
    fn accepts(&self, ip: std::net::IpAddr) -> bool {
        self.bind_ip
            .is_none_or(|bind| bind.is_ipv4() == ip.is_ipv4())
            && match self.ip_family.as_str() {
                "ipv4" => ip.is_ipv4(),
                "ipv6" => ip.is_ipv6(),
                _ => true,
            }
    }
    pub fn wants_push(&self) -> bool {
        !self.dry_run
            && !self.no_push
            && (self.test_url.is_some() || self.test_stream.is_some() || self.allow_push_original)
    }
}
pub fn registry() -> Value {
    serde_json::from_str(include_str!("../codes.json")).unwrap()
}
struct Report {
    publish: Option<publish::Stats>,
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
    fn record_server(&mut self, sample: Option<Value>, sending: bool) {
        if let Some(mut data) = sample {
            let active = data["active"] == true;
            data["during_publish"] = json!(sending);
            self.ev(data);
            if !sending {
                self.pass(
                    "F",
                    if active {
                        "独立查询时流在线，未验证本次推送"
                    } else {
                        "独立查询时流不在线，未执行推送"
                    },
                );
            } else if active {
                self.pass("F", "发送期间服务端报告流在线");
            } else {
                self.warn("SERVER_INACTIVE");
                self.check(
                    "F",
                    "WARN",
                    Some("SERVER_INACTIVE"),
                    "发送期间未观察到流在线，请检查收流状态和接口延迟",
                );
            }
        } else {
            self.warn("SERVER_DIAG_UNAVAILABLE");
            self.check(
                "F",
                "WARN",
                Some("SERVER_DIAG_UNAVAILABLE"),
                "未获取有效的服务端状态",
            );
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
        let passed = matches!(v["checks"][3]["status"].as_str(), Some("PASS" | "WARN"));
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
                "服务端已允许发布，测试音视频发送完成。请另行核实转码和播放。"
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
    if !o.valid_publish_settings() {
        return Err("PUBLISH_CONFIG_INVALID");
    }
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
            if let Some(value) = probes::observation(role, &o.probes[role]) {
                r.probes[role] = value;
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
    let addr = result?;
    if o.wants_push() && o.yes && !t.stream.is_empty() {
        logbook::event("PUSH_START", None);
        let pushed = timeout(sec(o.push_timeout), media::push(r, &t, o, rules, addr))
            .await
            .unwrap_or(Err("PUSH_TIMEOUT"));
        if let Some(stats) = &mut r.publish {
            stats.stop();
        }
        if let Err(c) = pushed {
            r.issue(c);
            if c == "UNKNOWN" && r.v["checks"][3]["status"] != "FAIL" {
                r.check(
                    "D",
                    "FAIL",
                    Some(c),
                    "媒体生成或传输未完成，请核对编码器与临时目录权限",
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
    if !t.stream.is_empty() && !o.dry_run && o.mode == "server_agent" && o.server_api_url.is_some()
    {
        if !o.wants_push() || !o.yes {
            r.record_server(server_status(o, &t).await, false);
        } else if r.publish.is_none() {
            r.check("F", "SKIP", None, "发布未启动，无法在发送期间查询");
        }
    }
    Ok(())
}
async fn server_status(o: &Options, t: &Target) -> Option<Value> {
    if o.mode != "server_agent" || o.dry_run {
        return None;
    }
    let url = o.server_api_url.as_ref()?;
    timeout(sec(3), async {
        let data = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?
            .get(url)
            .bearer_auth(std::env::var("RTMP_SERVER_TOKEN").ok()?)
            .query(&[("stream", &t.stream)])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        if data.content_length()? > 65536 {
            return None;
        }
        let data = data.json::<Value>().await.ok()?;
        Some(
            json!({"stage":"F","type":"server","active":data["active"].as_bool()?,
            "concurrency":data["concurrency"].as_u64(),"reject_code":data["reject_code"].as_i64()}),
        )
    })
    .await
    .ok()
    .flatten()
}
pub async fn diagnose(o: Options, rules: &media::Rules) -> Value {
    let mut r = Report {
        publish: None,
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
    if let Some(stats) = r.publish.take() {
        let completed = matches!(r.v["checks"][3]["status"].as_str(), Some("PASS" | "WARN"));
        if !completed && r.v["checks"][3]["status"] == "SKIP" {
            r.check("D", "FAIL", Some("DIAG_TIMEOUT"), "诊断超时，已停止试推");
        }
        r.ev(stats.evidence(completed));
        if o.mode == "server_agent" && o.server_api_url.is_some() {
            r.record_server(stats.server, true);
        }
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
            }
            r.issue(c)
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
