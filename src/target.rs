//! Parse once for preflight, original-stream protection and publication.
use crate::{Code, Options};
use url::Url;
pub(super) struct Target {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) secure: bool,
    pub(super) stream: String,
    pub(super) raw: String,
    pub(super) masked: String,
    pub(super) publish: Option<SplitPublish>,
}
// OBS passes the server URL to RTMP_SetupURL and the key to RTMP_AddStream.
// Keep these separate even when both contain query parameters.
pub(super) struct SplitPublish {
    pub(super) tc_url: String,
    pub(super) app: String,
    pub(super) playpath: String,
}
impl Target {
    pub(super) fn display_stream(&self) -> &str {
        "***"
    }

    // A different DNS name need not mean a different ingest endpoint. Compare
    // the publish route, not the last URL segment or the signed query strings.
    fn publish_route(&self) -> Option<String> {
        let p = self.publish.as_ref()?;
        let app = percent_encoding::percent_decode_str(split_query(&p.app).0).decode_utf8_lossy();
        let path = format!("{}/{}", split_query(&app).0, self.stream);
        Some(
            path.split('/')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }
}

fn split_query(s: &str) -> (&str, &str) {
    s.split_at(s.find('?').unwrap_or(s.len()))
}

// OBS librtmp RTMP_ParsePlaypath handles file suffixes before decoding the
// playpath. This is not form encoding: a literal '+' stays a plus.
fn obs_playpath(key: &str) -> Result<String, Code> {
    if key
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '#'))
    {
        return Err("URL_INVALID");
    }
    let slist = key
        .strip_prefix('?')
        .and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("slist=")));
    let (name, query) = split_query(slist.unwrap_or(key));
    let name = match name.rsplit_once('.') {
        Some((stem, "flv")) if slist.is_none() => stem.to_owned(),
        Some((stem, "mp4" | "f4v")) if !name.starts_with("mp4:") => format!("mp4:{stem}"),
        Some((stem, "mp3")) if !name.starts_with("mp3:") => format!("mp3:{stem}"),
        _ => name.to_owned(),
    };
    let encoded = format!("{name}{query}");
    let playpath = percent_encoding::percent_decode_str(&encoded)
        .decode_utf8()
        .map_err(|_| "URL_INVALID")?
        .into_owned();
    let stream = split_query(&playpath).0;
    if playpath.chars().any(char::is_control)
        || stream.contains("://")
        || stream.contains('\\')
        || stream
            .trim_start_matches('/')
            .split('/')
            .any(|s| matches!(s, "" | "." | ".."))
    {
        return Err("URL_INVALID");
    }
    Ok(playpath)
}

pub(super) fn parse(s: &str) -> Result<Target, Code> {
    let t = parse_endpoint(s, None, false)?;
    if t.publish.is_none() {
        return Err("URL_INVALID");
    }
    Ok(t)
}

// The bare-host shorthand is local only. An explicit OBS server URL without
// a path has an empty app; don't move any component of the key into it.
pub(super) fn local_target(address: &str, key: Option<&str>) -> Result<Target, Code> {
    let address = address.trim();
    let key = key.map(str::trim).filter(|s| !s.is_empty());
    if split_query(address).0.contains("://") {
        parse_endpoint(address, key, false)
    } else {
        parse_endpoint(&format!("rtmp://{address}"), key, true)
    }
}

fn parse_endpoint(address: &str, key: Option<&str>, bare: bool) -> Result<Target, Code> {
    let bad = "URL_INVALID";
    let u = Url::parse(address).map_err(|_| bad)?;
    if address
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
        || !matches!(u.scheme(), "rtmp" | "rtmps")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || u.port() == Some(0)
    {
        return Err(bad);
    }
    let host = u.host_str().ok_or(bad)?.trim_matches(['[', ']']).to_owned();
    let secure = u.scheme() == "rtmps";
    let mut masked = u.clone();
    masked.set_path("/***");
    masked.set_query(None);
    let mut t = Target {
        host,
        port: u.port().unwrap_or(if secure { 443 } else { 1935 }),
        secure,
        stream: String::new(),
        raw: address.into(),
        masked: masked.to_string(),
        publish: None,
    };

    // Use the original bytes for the signed app and key, not Url's normalized path.
    let (base, query) = split_query(address);
    let rest = base.split_once("://").ok_or(bad)?.1;
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    let (server, key) = match key {
        Some(key) if bare && path.trim_matches('/').is_empty() => {
            let (name, params) = split_query(key.trim_start_matches('/'));
            let (app, name) = name.split_once('/').unwrap_or(("live", name));
            if app.contains([':', '#', '\\'])
                || app.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(bad);
            }
            (
                format!("{}/{app}{query}", base.trim_end_matches('/')),
                format!("{name}{params}"),
            )
        }
        Some(key) if !rest.contains('/') && !query.is_empty() => {
            (format!("{base}/{query}"), key.to_owned())
        }
        Some(key) => (address.to_owned(), key.to_owned()),
        None => {
            if path.ends_with('/') || path.split('/').filter(|s| !s.is_empty()).count() < 2 {
                return Ok(t);
            }
            let (server, name) = base.rsplit_once('/').ok_or(bad)?;
            (server.to_owned(), format!("{name}{query}"))
        }
    };
    let playpath = obs_playpath(&key)?;
    t.stream = split_query(&playpath).0.to_owned();

    // Keep server and key parameters separate on the wire. Only auth() uses
    // this combined form to precheck expiry and required parameters.
    let (prefix, server_query) = split_query(&server);
    let (name, key_query) = split_query(&key);
    t.raw = format!(
        "{}/{}{server_query}",
        prefix.trim_end_matches('/'),
        name.trim_start_matches('/')
    );
    if !key_query.is_empty() {
        t.raw.push(if server_query.is_empty() { '?' } else { '&' });
        t.raw.push_str(&key_query[1..]);
    }

    // OBS strips a single slash at the end of a non-empty app (after any
    // query), but preserves the slash in "/live/?token=..." and in "/key".
    let (_, rest) = server.split_once("://").ok_or(bad)?;
    let app = rest.split_once('/').map_or("", |(_, path)| path);
    let app_path = percent_encoding::percent_decode_str(split_query(app).0).decode_utf8_lossy();
    if app_path.chars().any(char::is_control)
        || app_path.contains('\\')
        || app_path.split('/').any(|p| matches!(p, "." | ".."))
    {
        return Err(bad);
    }
    let (tc_url, app) = match app.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => (&server[..server.len() - 1], trimmed),
        Some(_) => (server.as_str(), ""),
        None => (server.as_str(), app),
    };
    t.publish = Some(SplitPublish {
        tc_url: tc_url.to_owned(),
        app: app.to_owned(),
        playpath,
    });
    Ok(t)
}

pub(super) fn target(o: &Options) -> Result<Target, Code> {
    // A link-only check of the test endpoint does not use the original key.
    if !o.wants_push() && o.test_stream.is_none() {
        if let Some(test) = &o.test_url {
            return parse(test);
        }
    }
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
            let (path, q) = split_query(source);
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
    // RTMP and RTMPS on their normal ports often publish to the same room.
    let shared_port =
        original.port == t.port || matches!((original.port, t.port), (1935, 443) | (443, 1935));
    if o.wants_push() && o.stability && original.publish.is_none() {
        return Err("PUBLISH_CONFIG_INVALID");
    }
    if o.wants_push() && shared_port && original.publish_route() == t.publish_route() {
        return Err("URL_INVALID");
    }
    Ok(t)
}
pub(super) fn auth(t: &Target, o: &Options) -> Result<String, Code> {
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
