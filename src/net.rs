use super::*;
use futures::future::join_all;
use std::{
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    time::Instant,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{
    rustls::{self, pki_types::ServerName, ClientConfig, RootCertStore},
    TlsConnector,
};

pub async fn tcp(addr: SocketAddr, secs: u64) -> Value {
    bound_probe(addr, secs, None).await
}

async fn dial(addr: SocketAddr, bind: Option<IpAddr>) -> std::io::Result<TcpStream> {
    if let Some(local) = bind {
        let socket = if local.is_ipv4() {
            tokio::net::TcpSocket::new_v4()?
        } else {
            tokio::net::TcpSocket::new_v6()?
        };
        socket.bind(SocketAddr::new(local, 0))?;
        socket.connect(addr).await
    } else {
        TcpStream::connect(addr).await
    }
}
async fn bound_probe(addr: SocketAddr, secs: u64, bind: Option<IpAddr>) -> Value {
    let start = Instant::now();
    let (state, error) = match timeout(sec(secs), dial(addr, bind)).await {
        Ok(Ok(_)) => ("OPEN", None),
        Err(_) => ("FILTERED", Some("timeout".into())),
        Ok(Err(e)) => (
            match e.kind() {
                ErrorKind::ConnectionRefused => "CLOSED",
                ErrorKind::TimedOut => "FILTERED",
                ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => "UNREACHABLE",
                _ => "UNKNOWN",
            },
            Some(e.to_string()),
        ),
    };
    json!({"stage":"B","type":"tcp_probe","target":addr,"state":state,"ms":start.elapsed().as_millis(),"error":error})
}

async fn tls(
    raw: TcpStream,
    host: &str,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, Code> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(|_| "TLS_HANDSHAKE_FAILED")?;
    TlsConnector::from(std::sync::Arc::new(cfg))
        .connect(name, raw)
        .await
        .map_err(|e| {
            if matches!(
                e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()),
                Some(rustls::Error::InvalidCertificate(_))
            ) {
                "RTMPS_CERT_INVALID"
            } else {
                "TLS_HANDSHAKE_FAILED"
            }
        })
}

async fn exchange(mut s: impl AsyncRead + AsyncWrite + Unpin) -> Result<(), String> {
    use rand::RngCore;
    let mut c = [0; 1537];
    c[0] = 3;
    rand::thread_rng().fill_bytes(&mut c[9..]);
    s.write_all(&c).await.map_err(|_| "C1")?;
    s.flush().await.map_err(|_| "flush C1")?;
    let version = s.read_u8().await.map_err(|_| "S0")?;
    if version != 3 {
        return Err(format!("S0={version}"));
    }
    let mut block = [0; 1536];
    s.read_exact(&mut block).await.map_err(|_| "short S1")?;
    // Some servers wait for C2 before sending S2. The second timestamp
    // may differ, but a simple v3 handshake must echo the random bytes.
    s.write_all(&block).await.map_err(|_| "C2")?;
    s.flush().await.map_err(|_| "flush")?;
    let mut echo = [0; 1536];
    s.read_exact(&mut echo).await.map_err(|_| "short S2")?;
    if echo[8..] != c[9..] {
        return Err("S2 random mismatch".to_owned());
    }
    Ok(())
}
pub(super) trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}
pub(super) async fn publish_socket(
    addr: SocketAddr,
    t: &Target,
    o: &Options,
) -> Result<Box<dyn Transport>, Code> {
    let tcp = timeout(sec(o.tcp_timeout), dial(addr, o.bind_ip))
        .await
        .map_err(|_| "RTMP_CONNECT_FAILED")?
        .map_err(|_| "RTMP_CONNECT_FAILED")?;
    timeout(sec(o.handshake_timeout), async {
        let mut io: Box<dyn Transport> = if t.secure {
            Box::new(tls(tcp, &t.host).await?)
        } else {
            Box::new(tcp)
        };
        exchange(&mut io)
            .await
            .map_err(|_| "RTMP_HANDSHAKE_FAILED")?;
        Ok(io)
    })
    .await
    .map_err(|_| "RTMP_HANDSHAKE_FAILED")?
}
async fn handshake(
    ip: SocketAddr,
    host: &str,
    secure: bool,
    limit: u64,
    bind: Option<IpAddr>,
) -> (Option<Code>, Value) {
    let start = Instant::now();
    let mut tls_established = false;
    let mut phase = "RTMP_HANDSHAKE_FAILED";
    let res = timeout(sec(limit), async {
        let raw = dial(ip, bind).await.map_err(|_| "reconnect".to_string())?;
        if secure {
            phase = "TLS_HANDSHAKE_FAILED";
            let s = tls(raw, host).await.map_err(|code| {
                phase = code;
                code.to_owned()
            })?;
            tls_established = true;
            phase = "RTMP_HANDSHAKE_FAILED";
            exchange(s).await
        } else {
            exchange(raw).await
        }
    })
    .await
    .unwrap_or_else(|_| Err("timeout".into()));
    let code = res.is_err().then_some(phase);
    (
        code,
        json!({"stage":"C","type":"handshake","target":ip,"tls":secure,"tls_established":tls_established,"code":code,"detail":res.err().unwrap_or("RTMP v3 · C2 已发送，S2 回显已验证".into()),"ms":start.elapsed().as_millis()}),
    )
}
async fn control(
    addr: SocketAddr,
    host: &str,
    secure: bool,
    compare: bool,
    bind: Option<IpAddr>,
) -> Value {
    let mut e = bound_probe(addr, 3, bind).await;
    e["type"] = json!(if secure {
        "control_443"
    } else {
        "protocol_control"
    });
    if compare {
        e["protocol"] = json!(if secure { "rtmps" } else { "rtmp" });
        if e["state"] == "OPEN" {
            let (code, detail) = handshake(addr, host, secure, 4, bind).await;
            e["handshake"] = json!(code.is_none());
            e["code"] = json!(code);
            e["handshake_ms"] = detail["ms"].clone();
            if secure {
                e["tls"] = detail["tls_established"].clone();
            }
        }
    } else if e["state"] == "OPEN" {
        e["tls"] = json!(matches!(
            timeout(sec(2), async {
                let raw = dial(addr, bind).await.map_err(|_| "TCP")?;
                tls(raw, host).await
            })
            .await,
            Ok(Ok(_))
        ));
    }
    e
}

pub(super) struct RoutePlan {
    ips: Vec<SocketAddr>,
    host: String,
    secure: bool,
    filtered_control: bool,
}
pub(super) type RouteSender = tokio::sync::oneshot::Sender<RoutePlan>;

pub(super) async fn supplement(plan: RoutePlan, o: &Options) -> Vec<Value> {
    let compare = async {
        // Never send app, key or publish to an alternate port.
        if o.trace != "all" || plan.filtered_control {
            return Vec::new();
        }
        let secure = !plan.secure;
        let port = if secure { 443 } else { 1935 };
        join_all(plan.ips.iter().filter(|ip| ip.port() != port).map(|addr| {
            control(
                SocketAddr::new(addr.ip(), port),
                &plan.host,
                secure,
                true,
                o.bind_ip,
            )
        }))
        .await
    };
    let (mut evidence, routes) = tokio::join!(compare, route::batch(&plan.ips, o));
    evidence.extend(routes);
    evidence
}

pub async fn run(
    r: &mut Report,
    t: &Target,
    o: &Options,
    routes: RouteSender,
) -> Result<SocketAddr, Code> {
    let start = Instant::now();
    let mut ips = vec![];
    for a in resolver::resolve(t, o).await? {
        if !ips.contains(&a) {
            ips.push(a)
        }
    }
    if ips.is_empty() {
        return Err("DNS_RESOLVE_FAILED");
    }
    if let Some(pin) = o.pin {
        if ips.iter().any(|a| a.ip() != pin) {
            return Err("TARGET_DENIED");
        }
    }
    ips.retain(|x| o.accepts(x.ip()));
    if ips.is_empty() {
        return Err("PUBLISH_CONFIG_INVALID");
    }
    r.ev(json!({"stage":"B","type":"dns","resolver":if t.host.parse::<IpAddr>().is_ok(){"literal"}else if o.resolver.as_ref().is_some_and(|s|s.starts_with("https://")){"DoH"}else if o.resolver.is_some(){"UDP"}else{"system"},"addresses":ips,"truncated":ips.len()>o.max_ips,"ms":start.elapsed().as_millis()}));
    ips.truncate(o.max_ips);
    let results = join_all(
        ips.iter()
            .map(|a| bound_probe(*a, o.tcp_timeout, o.bind_ip)),
    )
    .await;
    if o.pin.is_none() && matches!(o.trace.as_str(), "all" | "tcp" | "icmp" | "udp") {
        let _ = routes.send(RoutePlan {
            ips: ips.clone(),
            host: t.host.clone(),
            secure: t.secure,
            filtered_control: t.port == 1935 && results.iter().all(|v| v["state"] == "FILTERED"),
        });
    }
    let mut open = vec![];
    for (a, e) in ips.iter().zip(&results) {
        r.ev(e.clone());
        if e["state"] == "OPEN" {
            open.push(*a)
        }
    }
    if open.is_empty() {
        let all = |s: &str| results.iter().all(|v| v["state"] == s);
        if all("UNREACHABLE") {
            return Err("ROUTE_UNREACHABLE");
        }
        if all("UNKNOWN") {
            return Err("UNKNOWN");
        }
        let mut code = if all("CLOSED") {
            "CLOSED_UNVERIFIED"
        } else {
            "NETWORK_BLOCKED_UNVERIFIED"
        };
        if all("FILTERED") && t.port == 1935 {
            let controls = join_all(ips.iter().map(|a| {
                control(
                    SocketAddr::new(a.ip(), 443),
                    &t.host,
                    true,
                    o.pin.is_none() && o.trace == "all",
                    o.bind_ip,
                )
            }))
            .await;
            for e in controls {
                if e["state"] == "OPEN" {
                    code = "PORT_BLOCKED_BY_POLICY"
                }
                r.ev(e)
            }
        }
        return Err(code);
    }
    if open.len() < ips.len() {
        r.warn("PARTIAL_REACHABILITY")
    }
    r.pass(
        "B",
        format!("{} / {} 个地址 TCP 可达", open.len(), ips.len()),
    );
    let hs = join_all(
        open.iter()
            .map(|a| handshake(*a, &t.host, t.secure, o.handshake_timeout, o.bind_ip)),
    )
    .await;
    for (_, e) in &hs {
        r.ev(e.clone())
    }
    let Some(index) = hs.iter().position(|x| x.0.is_none()) else {
        return Err(hs[0].0.unwrap());
    };
    if hs.iter().any(|x| x.0.is_some()) {
        r.warn("PARTIAL_REACHABILITY")
    }
    r.pass(
        "C",
        if t.secure {
            "RTMPS · TLS 证书和 RTMP v3 握手通过"
        } else {
            "RTMP v3 握手完成"
        },
    );
    Ok(open[index])
}

pub fn refine(base: Code, p: &Value, filtered: bool) -> Code {
    let s = &p["server_agent"];
    if !filtered {
        if base == "CLOSED_UNVERIFIED" {
            if s["listener"] == "loopback" && s["loopback"] == "OPEN" && s["lan"] == "CLOSED" {
                return "BIND_LOCALHOST_ONLY";
            }
            if s["listener"] == "none" && s["loopback"] == "CLOSED" && s["lan"] == "CLOSED" {
                return "PORT_NOT_LISTENING";
            }
        }
        return base;
    }
    if p["subnet_probe"] == "OPEN" && p["public_probe"] == "FILTERED" {
        "SECURITY_GROUP_BLOCKED"
    } else if s["lan"] == "OPEN" && p["subnet_probe"] == "FILTERED" {
        "HOST_FIREWALL_BLOCKED"
    } else {
        base
    }
}

#[cfg(target_os = "linux")]
async fn listener(port: u16) -> Option<&'static str> {
    let mut state = "none";
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        for line in std::fs::read_to_string(path).ok()?.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            let (ip, p) = fields.get(1)?.split_once(':')?;
            if fields.get(3) == Some(&"0A") && u16::from_str_radix(p, 16).ok()? == port {
                let mut bytes = Vec::new();
                for chunk in ip.as_bytes().as_chunks::<8>().0 {
                    bytes.extend(
                        u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16)
                            .ok()?
                            .to_ne_bytes(),
                    )
                }
                let local = match bytes.len() {
                    4 => bytes[0] == 127,
                    16 => std::net::Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?).is_loopback(),
                    _ => return None,
                };
                if !local {
                    return Some("bound");
                }
                state = "loopback"
            }
        }
    }
    Some(state)
}
#[cfg(any(target_os = "windows", target_os = "macos"))]
async fn listener(port: u16) -> Option<&'static str> {
    #[cfg(target_os="windows")]
 let (program,args)=("powershell.exe",vec!["-NoProfile".to_owned(),"-NonInteractive".into(),"-Command".into(),format!("Get-NetTCPConnection -State Listen -ErrorAction Stop | Where-Object LocalPort -eq {port} | Select-Object -ExpandProperty LocalAddress")]);
    #[cfg(target_os = "macos")]
    let (program, args) = (
        "/usr/sbin/netstat",
        vec!["-an".to_string(), "-p".into(), "tcp".into()],
    );
    let output = timeout(
        sec(3),
        tokio::process::Command::new(program)
            .args(args)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut state = "none";
    for line in std::str::from_utf8(&output.stdout).ok()?.lines() {
        #[cfg(target_os = "windows")]
        let host = line.trim();
        #[cfg(target_os = "macos")]
        let host = {
            if !line.contains("LISTEN") {
                continue;
            }
            let (addr, p) = line.split_whitespace().nth(3)?.rsplit_once('.')?;
            if p.parse::<u16>().ok()? != port {
                continue;
            }
            addr
        };
        if host == "*" || !host.parse::<IpAddr>().ok()?.is_loopback() {
            return Some("bound");
        }
        state = "loopback"
    }
    Some(state)
}
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
async fn listener(_: u16) -> Option<&'static str> {
    None
}
pub async fn local(port: u16, lan: IpAddr) -> Value {
    let (a, b) = tokio::join!(
        tcp(SocketAddr::from(([127, 0, 0, 1], port)), 5),
        tcp(SocketAddr::new(lan, port), 5)
    );
    json!({"listener":listener(port).await,"loopback":a["state"],"lan":b["state"],"tests":[a,b]})
}
