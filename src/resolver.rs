// Minimal A/AAAA client for explicitly selected UDP and DNS-over-HTTPS resolvers.
use super::*;
use std::net::{IpAddr, SocketAddr};
fn query(host: &str, typ: u16, id: u16) -> Option<Vec<u8>> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    if !host.is_ascii() || host.len() > 254 {
        return None;
    }
    for label in host.trim_end_matches('.').split('.') {
        if !(1..=63).contains(&label.len()) {
            return None;
        }
        q.push(label.len() as u8);
        q.extend(label.as_bytes())
    }
    q.push(0);
    q.extend(typ.to_be_bytes());
    q.extend([0, 1]);
    Some(q)
}
fn word(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn name(b: &[u8], i: &mut usize) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut pos = *i;
    let mut jumped = false;
    for _ in 0..128 {
        let n = *b.get(pos)? as usize;
        if n >= 192 {
            let next = (word(b, pos)? & 0x3fff) as usize;
            if next >= pos {
                return None;
            }
            if !jumped {
                *i = pos + 2;
                jumped = true
            }
            pos = next;
            continue;
        }
        if n > 63 {
            return None;
        }
        out.extend_from_slice(b.get(pos..pos + n + 1)?);
        pos += n + 1;
        if n == 0 {
            if !jumped {
                *i = pos
            }
            out.make_ascii_lowercase();
            return Some(out);
        }
    }
    None
}
fn answers(q: &[u8], b: &[u8]) -> Option<Vec<IpAddr>> {
    if b.get(..2) != q.get(..2) || word(b, 2)? & 0xfa0f != 0x8000 || word(b, 4)? != 1 {
        return None;
    }
    let mut i = 12;
    let mut owner = name(b, &mut i)?;
    if !q.get(12..q.len() - 4)?.eq_ignore_ascii_case(&owner)
        || b.get(i..i + 4)? != q.get(q.len() - 4..)?
    {
        return None;
    }
    let typ = word(b, i)?;
    i += 4;
    let mut out = vec![];
    for _ in 0..word(b, 6)? {
        let key = name(b, &mut i)?;
        let kind = word(b, i)?;
        let class = word(b, i + 2)?;
        let size = word(b, i + 8)? as usize;
        i += 10;
        let data = b.get(i..i + size)?;
        if owner == key && class == 1 {
            if kind == 5 {
                let mut start = i;
                owner = name(b, &mut start)?;
                if start != i + size {
                    return None;
                }
            } else if kind == typ {
                match (kind, size) {
                    (1, 4) => out.push(IpAddr::from(<[u8; 4]>::try_from(data).ok()?)),
                    (28, 16) => out.push(IpAddr::from(<[u8; 16]>::try_from(data).ok()?)),
                    _ => return None,
                }
            }
        }
        i += size
    }
    Some(out)
}
async fn lookup(host: &str, server: &str, typ: u16) -> Option<Vec<IpAddr>> {
    let encrypted = server.starts_with("https://");
    let q = query(host, typ, if encrypted { 0 } else { rand::random() })?;
    if encrypted {
        let endpoint = Url::parse(server).ok()?;
        if !endpoint.username().is_empty() || endpoint.password().is_some() {
            return None;
        }
        let mut res = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?
            .post(endpoint)
            .header("Content-Type", "application/dns-message")
            .header("Accept", "application/dns-message")
            .body(q.clone())
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let mut buf = vec![];
        while let Some(chunk) = res.chunk().await.ok()? {
            if buf.len() + chunk.len() > 65535 {
                return None;
            }
            buf.extend(chunk)
        }
        answers(&q, &buf)
    } else {
        let addr = SocketAddr::new(server.parse().ok()?, 53);
        let socket = tokio::net::UdpSocket::bind(if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })
        .await
        .ok()?;
        socket.connect(addr).await.ok()?;
        socket.send(&q).await.ok()?;
        let mut buf = [0; 4096];
        let n = socket.recv(&mut buf).await.ok()?;
        answers(&q, &buf[..n])
    }
}
pub(super) async fn resolve(t: &Target, o: &Options) -> Result<Vec<SocketAddr>, Code> {
    if let Ok(ip) = t.host.parse() {
        return Ok(vec![SocketAddr::new(ip, t.port)]);
    }
    if let Some(server) = &o.resolver {
        let query = |kind| timeout(sec(o.dns_timeout), lookup(&t.host, server, kind));
        let (a, b) = tokio::join!(query(1), query(28));
        let expired = a.is_err() || b.is_err();
        let ips: Vec<_> = [a, b]
            .into_iter()
            .filter_map(Result::ok)
            .flatten()
            .flatten()
            .map(|ip| SocketAddr::new(ip, t.port))
            .collect();
        if ips.is_empty() && expired {
            return Err("DNS_TIMEOUT");
        }
        Ok(ips)
    } else {
        Ok(timeout(
            sec(o.dns_timeout),
            tokio::net::lookup_host((t.host.as_str(), t.port)),
        )
        .await
        .map_err(|_| "DNS_TIMEOUT")?
        .map_err(|_| "DNS_RESOLVE_FAILED")?
        .collect())
    }
}
#[test]
fn dns_wire() {
    let q = query("host.example", 1, 2).unwrap();
    let mut reply = q.clone();
    reply[2] = 0x81;
    reply[7] = 1;
    reply.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 192, 0, 2, 1]);
    assert_eq!(answers(&q, &reply).unwrap()[0].to_string(), "192.0.2.1");
    for i in 0..reply.len() {
        assert!(answers(&q, &reply[..i]).is_none())
    }
    reply[0] = 1;
    assert!(answers(&q, &reply).is_none());
}
