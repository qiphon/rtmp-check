// Bounded, local diagnostics. No push URL, application or signature crosses the process boundary.
use super::*;
use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
};

#[derive(Default)]
struct Hop {
    samples: Vec<Option<f64>>,
    addresses: Vec<IpAddr>,
    metadata: BTreeMap<IpAddr, Value>,
}
impl Hop {
    fn sample(&mut self, ip: Option<IpAddr>, rtt: Option<f64>) {
        if let Some(addr) = ip {
            if !self.addresses.contains(&addr) {
                self.addresses.push(addr)
            }
        }
        self.samples.push(rtt)
    }
    fn render(&self, ttl: u8) -> Value {
        let times: Vec<_> = self.samples.iter().flatten().copied().collect();
        let n = times.len();
        let mean = (n > 0).then(|| times.iter().sum::<f64>() / n as f64);
        let deviation =
            mean.map(|m| (times.iter().map(|x| (x - m).powi(2)).sum::<f64>() / n as f64).sqrt());
        json!({"ttl":ttl,"addresses":self.addresses,"nodes":self.metadata,"sent":self.samples.len(),"received":n,
 "loss_pct":100.0*(self.samples.len()-n) as f64/self.samples.len() as f64,
 "last_ms":self.samples.last(),"avg_ms":mean,"min_ms":times.iter().copied().reduce(f64::min),
 "max_ms":times.iter().copied().reduce(f64::max),"stddev_ms":deviation,"samples_ms":self.samples})
    }
}
type Rows = BTreeMap<u8, Hop>;
fn ms(s: &str) -> Option<f64> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| (0.0..=60000.0).contains(x))
}
fn raw(line: &str, rows: &mut Rows) -> Option<()> {
    let f: Vec<_> = line.trim().split('|').collect();
    if f.len() != 12 {
        return None;
    }
    let ttl = f[0].parse::<u8>().ok().filter(|v| (1..=32).contains(v))?;
    if f[1] == "*" {
        rows.entry(ttl).or_default().sample(None, None);
        return Some(());
    }
    let addr = f[1].parse::<IpAddr>().ok()?;
    let rtt = ms(f[3])?;
    let hop = rows.entry(ttl).or_default();
    hop.sample(Some(addr), Some(rtt));
    hop.metadata.insert(addr,json!({"ptr":f[2],"asn":f[4],"country":f[5],"region":f[6],"city":f[7],"district":f[8],"owner":f[9]}));
    Some(())
}
// Numeric-only output is independent of the system UI language.
fn system_line(line: &str, windows: bool, rows: &mut Rows) -> Option<()> {
    let mut parts = line.split_whitespace();
    let ttl = parts
        .next()?
        .parse::<u8>()
        .ok()
        .filter(|v| (1..=32).contains(v))?;
    let parts: Vec<_> = parts.collect();
    let mut addr = if windows {
        parts.last()?.parse().ok()
    } else {
        None
    };
    for (i, p) in parts.iter().enumerate() {
        if let Ok(ip) = p.parse::<IpAddr>() {
            addr = Some(ip)
        } else if *p == "*" {
            rows.entry(ttl).or_default().sample(None, None)
        } else if parts.get(i + 1) == Some(&"ms") {
            if let Some(t) = if *p == "<1" { Some(0.5) } else { ms(p) } {
                rows.entry(ttl).or_default().sample(addr, Some(t))
            }
        }
    }
    Some(())
}
fn next(ip: SocketAddr, o: &Options) -> Command {
    let mut cmd = Command::new(&o.nexttrace_path);
    cmd.args([
        "--mtr",
        "--raw",
        "-q",
        if o.mtr { "5" } else { "1" },
        "--max-hops",
        "30",
        "--timeout",
        "900",
        "--no-color",
    ]);
    if !o.rdns {
        cmd.arg("--no-rdns");
    }
    if let Some(db) = &o.mmdb {
        cmd.args(["-d", "IPInfoLocal"])
            .env("NEXTTRACE_IPINFOLOCALPATH", db);
    } else if !o.online_geo {
        cmd.args(["-d", "disable-geoip"]);
    }
    match o.trace.as_str() {
        "tcp" | "udp" => {
            cmd.arg(format!("--{}", o.trace))
                .arg("--port")
                .arg(ip.port().to_string());
        }
        _ => {}
    }
    cmd.arg(ip.ip().to_string());
    cmd
}
fn system(ip: SocketAddr, o: &Options) -> Option<Command> {
    if cfg!(windows) {
        if o.trace != "icmp" {
            return None;
        }
        let mut c = Command::new("tracert.exe");
        c.args(["-d", "-h", "30", "-w", "500"])
            .arg(ip.ip().to_string());
        Some(c)
    } else {
        let mut c = Command::new("traceroute");
        c.args([
            "-n",
            "-m",
            "30",
            "-w",
            "1",
            "-q",
            if o.mtr { "5" } else { "1" },
        ]);
        match o.trace.as_str() {
            "tcp" => {
                c.arg("-T").arg("-p").arg(ip.port().to_string());
            }
            "udp" => {
                c.arg("-U").arg("-p").arg(ip.port().to_string());
            }
            _ => {
                c.arg("-I");
            }
        }
        c.arg(ip.ip().to_string());
        Some(c)
    }
}
async fn collect(mut cmd: Command, native: bool, rows: &mut Rows) -> Result<(), Code> {
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env_remove("RTMP_TOKEN")
        .env_remove("RTMP_SERVER_TOKEN")
        .env_remove("RTMP_SERVER_AGENT_TOKEN")
        .env_remove("RTMP_SUBNET_PROBE_TOKEN")
        .env_remove("RTMP_PUBLIC_PROBE_TOKEN")
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "missing"
            } else {
                "failed"
            }
        })?;
    let mut lines = BufReader::new(child.stdout.take().unwrap().take(262144)).split(b'\n');
    while let Some(bytes) = lines.next_segment().await.map_err(|_| "failed")? {
        let line = String::from_utf8_lossy(&bytes);
        if native {
            raw(&line, rows);
        } else {
            system_line(&line, cfg!(windows), rows);
        }
    }
    if child.wait().await.is_ok_and(|s| s.success()) && !rows.is_empty() {
        Ok(())
    } else {
        Err("failed")
    }
}
pub(super) async fn batch(ips: &[SocketAddr], o: &Options) -> Vec<Value> {
    use futures::{stream, StreamExt};
    let protocols: &[&str] = match o.trace.as_str() {
        "all" => &["icmp", "tcp", "udp"],
        "tcp" => &["tcp"],
        "udp" => &["udp"],
        "icmp" => &["icmp"],
        _ => return vec![],
    };
    let targets = match o.trace_index {
        0 => ips,
        n if n <= ips.len() => &ips[n - 1..n],
        _ => {
            return vec![
                json!({"stage":"B","type":"route","status":"UNAVAILABLE","detail":"所选地址序号超出已探测范围","hops":[]}),
            ]
        }
    };
    // At most four DNS records × three protocols by default. Keep the same
    // concurrency ceiling even if a local CLI caller increases max_ips.
    let mut jobs = Vec::new();
    for &addr in targets {
        for &protocol in protocols {
            jobs.push(async move {
                let opts = Options {
                    trace: protocol.into(),
                    mtr: o.mtr,
                    rdns: o.rdns,
                    mmdb: o.mmdb.clone(),
                    online_geo: o.online_geo,
                    nexttrace_path: o.nexttrace_path.clone(),
                    ..Default::default()
                };
                run(addr, &opts).await
            });
        }
    }
    stream::iter(jobs).buffered(12).collect().await
}

// No traceroute helper is necessary for an endpoint-only UDP observation.
// A successful send alone does not imply an open port.
async fn udp_endpoint(addr: SocketAddr) -> &'static str {
    let observe = async {
        let bind = if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = tokio::net::UdpSocket::bind(bind).await?;
        socket.connect(addr).await?;
        socket.send(&[]).await?;
        socket.recv(&mut [0; 32]).await
    };
    match timeout(Duration::from_millis(900), observe).await {
        Ok(Ok(_)) => "已收到 UDP 响应",
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => "UDP 端口拒绝",
        Ok(Err(_)) => "无法检测 UDP 端口",
        Err(_) => "UDP 无响应，端口状态未知",
    }
}

async fn run(ip: SocketAddr, o: &Options) -> Value {
    let mut rows = Rows::new();
    let mut engine = "NextTrace";
    let result = timeout(sec(13), async {
        let first = collect(next(ip, o), true, &mut rows).await;
        if first.is_err() && rows.is_empty() {
            if let Some(cmd) = system(ip, o) {
                engine = if cfg!(windows) {
                    "tracert"
                } else {
                    "traceroute"
                };
                return collect(cmd, false, &mut rows).await;
            }
        }
        first
    })
    .await
    .unwrap_or(Err("timeout"));
    let reached = rows.values().any(|h| h.addresses.contains(&ip.ip()));
    let hops: Vec<_> = rows.iter().map(|(&ttl, h)| h.render(ttl)).collect();
    let detail = match result {
        Err("missing") => "未找到可用工具，请安装 NextTrace 并加入 PATH",
        Err("timeout") => "追踪达到 13 秒上限，仅显示已收到的样本",
        Err(_) => "工具运行失败，请检查版本、权限及 Windows Npcap",
        Ok(()) if !reached => "未观察到终点应答，不能据此判定推流被拦截",
        Ok(()) => "已观察到终点应答",
    };
    let detail = if hops.is_empty() && o.trace == "udp" {
        format!("{}。仅检测终点，{detail}", udp_endpoint(ip).await)
    } else if hops.is_empty() && o.trace == "tcp" {
        format!("终点详见 TCP 可达性。{detail}")
    } else {
        detail.to_owned()
    };
    json!({"stage":"B","type":"route","target":ip,"protocol":o.trace,"engine":engine,"mtr":o.mtr,
 "status":if result.is_ok(){"OK"}else if hops.is_empty(){"UNAVAILABLE"}else{"PARTIAL"},
 "detail":detail,"reached":reached,"hops":hops})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn samples() {
        let mut rows = Rows::new();
        for line in [
            "2|192.0.2.1|router|12|64512|CN|SH|Shanghai||Example||",
            "2|*||||||||||",
            "2|2001:db8::2||16||||||||",
            "1|*||||||||||",
        ] {
            raw(line, &mut rows).unwrap()
        }
        assert!(raw("info", &mut rows).is_none());
        assert!(raw("1|192.0.2.1||NaN||||||||", &mut rows).is_none());
        let row = rows[&2].render(2);
        assert_eq!(row["received"], 2);
        assert_eq!(row["sent"], 3);
        assert_eq!(row["avg_ms"], 14.0);
        assert_eq!(row["stddev_ms"], 2.0);
        assert_eq!(row["nodes"]["192.0.2.1"]["asn"], "64512");
        assert_eq!(rows[&1].render(1)["avg_ms"], Value::Null);
    }
    #[test]
    fn platforms() {
        let mut rows = Rows::new();
        system_line(" 1    <1 ms    2 ms    *   192.0.2.10", true, &mut rows);
        system_line(
            " 2  2001:db8::1  5.123 ms * 2001:db8::2  10.500 ms",
            false,
            &mut rows,
        );
        assert_eq!(rows[&1].samples, vec![Some(0.5), Some(2.), None]);
        assert_eq!(rows[&2].addresses.len(), 2);
    }
    #[test]
    fn only_address() {
        let o = Options {
            push_url: "rtmp://host/live/secret?sign=private".into(),
            trace: "tcp".into(),
            ..Default::default()
        };
        let c = next("[::1]:1936".parse().unwrap(), &o);
        let args: Vec<_> = c.as_std().get_args().map(|s| s.to_str().unwrap()).collect();
        assert_eq!(args.last(), Some(&"::1"));
        assert!(args.contains(&"1936") && args.contains(&"disable-geoip"));
        assert!(!args.join(" ").contains("secret"));
    }
}
