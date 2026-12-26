// Local desktop only. Treat pasted commands as data; never invoke a shell or curl.
use futures::{stream, StreamExt};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE, COOKIE, REFERER, USER_AGENT},
    Client, Method, Url,
};
use serde::Serialize;
use std::time::Duration;
use tokio::time::Instant;

const MAX_REQUESTS: usize = 100;
const MAX_INPUT: usize = 1024 * 1024;
const MAX_RESPONSE: usize = 8 * 1024 * 1024;

struct Request {
    url: Url,
    method: Method,
    headers: HeaderMap,
    body: Option<String>,
}

impl Request {
    fn read_only(&self) -> bool {
        matches!(self.method, Method::GET | Method::HEAD | Method::OPTIONS)
            && self.body.is_none()
            && ![
                "x-http-method-override",
                "x-http-method",
                "x-method-override",
            ]
            .iter()
            .any(|key| self.headers.contains_key(*key))
    }
}

// Browser "Copy all as cURL" uses newline/semicolon separators and line continuations.
// A deliberately small grammar keeps quoted payloads intact without expanding variables.
fn parse(input: &str) -> Result<Vec<Request>, String> {
    if input.len() > MAX_INPUT || input.contains('\0') {
        return Err("输入包含无效字符或超过 1 MiB，请分批粘贴。".into());
    }
    let input = input.replace("\r\n", "\n");
    let mut chars = input.chars().chain(['\n']).peekable();
    let mut requests = vec![];
    let mut args = Vec::new();
    let mut token = String::new();
    let mut started = false;
    let mut quote = None;
    while let Some(c) = chars.next() {
        if quote == Some('$') {
            // Chrome uses Bash ANSI-C quoting for multiline data and escaped apostrophes.
            match c {
                '\'' => quote = None,
                '\\' => token.push(match chars.next() {
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some(x @ ('\'' | '"' | '\\')) => x,
                    _ => return Err("不支持该转义，请使用普通引号和内联文本。".into()),
                }),
                _ => token.push(c),
            }
        } else if c == '$' && quote.is_none() && chars.peek() == Some(&'\'') {
            chars.next();
            quote = Some('$');
            started = true;
        } else if quote == Some(c) {
            quote = None;
        } else if quote == Some('\'') {
            token.push(c);
        } else if c == '\\' || (c == '^' && quote.is_none()) {
            let next = chars.next().ok_or("命令末尾有未完成的转义符。")?;
            if next == '\n' {
                continue;
            }
            if c == '^' && next == '"' {
                quote = Some('"');
            } else {
                if quote.is_some() && !matches!(next, '"' | '\\' | '$' | '`') {
                    token.push(c);
                }
                token.push(next);
            }
            started = true;
        } else if quote == Some('"') {
            // Chrome's Windows format wraps arguments with ^" ... ^".
            if c == '^' && chars.peek() == Some(&'"') {
                chars.next();
                quote = None;
            } else {
                token.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            started = true;
        } else if c.is_whitespace() || c == ';' {
            if started {
                args.push(std::mem::take(&mut token));
                started = false;
                if args.len() > 512 {
                    return Err("单条命令的参数过多。".into());
                }
            }
            if matches!(c, ';' | '\n') && !args.is_empty() {
                if requests.len() == MAX_REQUESTS {
                    return Err("每批最多 100 条请求。".into());
                }
                let req = command(std::mem::take(&mut args))
                    .map_err(|reason| format!("第 {} 条命令：{reason}", requests.len() + 1))?;
                requests.push(req);
            }
        } else {
            if matches!(c, '|' | '>' | '<' | '`' | '$' | '&') {
                return Err(
                    "请使用浏览器复制的 cURL（bash），不要包含管道、变量或其他命令。".into(),
                );
            }
            token.push(c);
            started = true;
        }
    }
    if quote.is_some() || started || !args.is_empty() {
        return Err("引号未闭合或命令未结束。".into());
    }
    if requests.is_empty() {
        return Err("请先粘贴 cURL 命令。".into());
    }
    Ok(requests)
}

fn command(args: Vec<String>) -> Result<Request, &'static str> {
    let mut args = args.into_iter();
    if !matches!(args.next().as_deref(), Some("curl" | "curl.exe")) {
        return Err("每条请求需要以 curl 开头，请复制 cURL（bash）格式。");
    }
    let mut url = None;
    let mut headers = HeaderMap::new();
    let mut method = None;
    let mut body = None;
    let mut compressed = false;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or("缺少参数值。");
        match arg.as_str() {
            "--compressed" => compressed = true,
            "--globoff" | "-g" | "-s" | "--silent" => {}
            "-X" | "--request" => {
                let m = value()?.to_ascii_uppercase();
                if !matches!(
                    m.as_str(),
                    "GET" | "HEAD" | "OPTIONS" | "POST" | "PUT" | "DELETE" | "PATCH"
                ) || method.is_some()
                {
                    return Err("请求方法不支持或重复。");
                }
                method = Some(Method::from_bytes(m.as_bytes()).map_err(|_| "请求方法无效。")?);
            }
            "-H" | "--header" | "-b" | "--cookie" | "-A" | "--user-agent" | "-e" | "--referer" => {
                let raw = value()?;
                let (name, val) = match arg.as_str() {
                    "-b" | "--cookie" if raw.contains('=') => (COOKIE, raw.as_str()),
                    "-b" | "--cookie" => return Err("不读取 Cookie 文件。"),
                    "-A" | "--user-agent" => (USER_AGENT, raw.as_str()),
                    "-e" | "--referer" => (REFERER, raw.as_str()),
                    _ => {
                        let (key, val) = raw.split_once(':').ok_or("请求头格式错误。")?;
                        (
                            HeaderName::from_bytes(key.as_bytes())
                                .map_err(|_| "请求头名称无效。")?,
                            val.trim(),
                        )
                    }
                };
                match name.as_str() {
                    "content-length" | "connection" => continue, // rebuilt by the HTTP client
                    "host"
                    | "transfer-encoding"
                    | "proxy-authorization"
                    | "upgrade"
                    | "te"
                    | "trailer" => return Err("不允许覆盖主机或传输控制头。"),
                    _ => {}
                }
                headers.append(
                    name,
                    HeaderValue::from_str(val).map_err(|_| "请求头格式错误。")?,
                );
            }
            "--data-raw" | "-d" | "--data" | "--data-binary" => {
                let data = value()?;
                if body.is_some() || (arg != "--data-raw" && data.starts_with('@')) {
                    return Err("仅支持单个内联请求体，不读取文件。");
                }
                body = Some(data);
            }
            flag if flag.starts_with('-') && flag != "--url" => {
                return Err("存在不支持的选项，请使用浏览器复制的 cURL（bash）。")
            }
            _ => {
                let raw = if arg == "--url" { value()? } else { arg };
                let target = Url::parse(&raw).map_err(|_| "请检查 HTTP(S) 地址。")?;
                if url.is_some()
                    || !matches!(target.scheme(), "http" | "https")
                    || target.host().is_none()
                    || !target.username().is_empty()
                    || target.password().is_some()
                {
                    return Err("每条命令仅支持一个不含用户信息的 HTTP(S) 地址。");
                }
                url = Some(target);
            }
        }
    }
    let method = method.unwrap_or(if body.is_some() {
        Method::POST
    } else {
        Method::GET
    });
    if compressed {
        headers
            .entry(reqwest::header::ACCEPT_ENCODING)
            .or_insert(HeaderValue::from_static("gzip, deflate, br, zstd"));
    }
    if body.is_some() && !headers.contains_key(CONTENT_TYPE) {
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
    }
    Ok(Request {
        url: url.ok_or("缺少请求地址。")?,
        method,
        headers,
        body,
    })
}

#[derive(Serialize)]
pub struct Preview {
    method: String,
    origin: String,
    path: String,
    read_only: bool,
    credentials: bool,
}

#[cfg_attr(feature = "desktop", tauri::command)]
pub fn preview_http(input: String) -> Result<Vec<Preview>, String> {
    Ok(parse(&input)?
        .iter()
        .map(|r| Preview {
            method: r.method.to_string(),
            origin: r.url.origin().ascii_serialization(),
            path: r.url.path().to_string(),
            read_only: r.read_only(),
            credentials: r.headers.contains_key(COOKIE) || r.headers.contains_key("authorization"),
        })
        .collect())
}

#[derive(Default, Serialize)]
struct Sample {
    // A null sample is excluded by the write policy. A sample with no
    // timings was selected but never started.
    start_ms: Option<u64>,
    elapsed_ms: Option<u64>,
    headers_ms: Option<u64>,
    status: Option<u16>,
    protocol: Option<String>,
    retry_after_seconds: Option<u64>,
    timed_out: bool,
    error: Option<&'static str>,
}

impl Sample {
    fn unsent(reason: &'static str) -> Self {
        Self {
            error: Some(reason),
            ..Default::default()
        }
    }

    fn fail(&mut self, err: reqwest::Error) {
        self.timed_out = err.is_timeout();
        self.error = Some(failure(&err));
    }
}

fn failure(err: &reqwest::Error) -> &'static str {
    use std::error::Error;
    if err.is_timeout() {
        return "请求超时";
    }
    let mut source = err.source();
    while let Some(e) = source {
        if e.is::<tokio_rustls::rustls::Error>() {
            return "TLS 握手或证书错误";
        }
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            match io.kind() {
                std::io::ErrorKind::ConnectionRefused => return "连接被拒绝",
                std::io::ErrorKind::ConnectionReset => return "连接被重置",
                _ => {}
            }
        }
        source = e.source();
    }
    if err.is_connect() {
        "连接失败，请核对 DNS、网络和证书"
    } else {
        "请求或响应传输失败"
    }
}

async fn send(client: &Client, r: &Request, start: Instant, sample: &mut Sample) {
    let mut req = client
        .request(r.method.clone(), r.url.clone())
        .headers(r.headers.clone());
    if let Some(data) = &r.body {
        req = req.body(data.clone());
    }
    match req.send().await {
        Err(e) => sample.fail(e),
        Ok(mut res) => {
            sample.headers_ms = Some(start.elapsed().as_millis() as u64);
            sample.status = Some(res.status().as_u16());
            sample.retry_after_seconds = res
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse().ok());
            sample.protocol = Some(format!("{:?}", res.version()));
            let mut bytes = 0;
            loop {
                match res.chunk().await {
                    Ok(Some(chunk)) => {
                        bytes += chunk.len();
                        if bytes > MAX_RESPONSE {
                            sample.error = Some("响应超过 8 MiB，已停止读取");
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        sample.fail(e);
                        break;
                    }
                }
            }
        }
    }
}

async fn round(
    requests: &[Request],
    concurrency: usize,
    writes: bool,
    http1: bool,
    serial: Option<&[Option<Sample>]>,
    budget: Duration,
) -> Result<Vec<Option<Sample>>, String> {
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(12));
    if http1 {
        builder = builder.http1_only();
    }
    let client = builder.build().map_err(|_| "无法创建 HTTP 客户端。")?;
    let start = Instant::now();
    let deadline = start + budget;
    let mut samples: Vec<Option<Sample>> = (0..requests.len()).map(|_| None).collect();
    let indices = (0..requests.len()).filter(|&i| writes || requests[i].read_only());
    let work = stream::iter(indices)
        .map(|index| {
            let r = &requests[index];
            let client = &client;
            async move {
                if let Some(previous) = serial {
                    let Some(first) = previous[index].as_ref().filter(|s| s.start_ms.is_some())
                    else {
                        return (index, Sample::unsent("逐条轮未发送，本轮不重放"));
                    };
                    if first.timed_out && !r.read_only() {
                        return (index, Sample::unsent("逐条轮写入结果不确定，本轮不重放"));
                    }
                }
                let began = Instant::now();
                if began >= deadline {
                    return (index, Sample::unsent("本轮超时，未发送"));
                }
                // Keep headers and timing if the deadline interrupts body transfer.
                let mut sample = Sample {
                    start_ms: Some((began - start).as_millis() as u64),
                    ..Default::default()
                };
                if tokio::time::timeout_at(deadline, send(client, r, began, &mut sample))
                    .await
                    .is_err()
                {
                    sample.timed_out = true;
                    sample.error = Some("本轮超时，结果不确定");
                }
                sample.elapsed_ms = Some(began.elapsed().as_millis() as u64);
                (index, sample)
            }
        })
        .buffer_unordered(concurrency);
    futures::pin_mut!(work);
    while let Some((i, s)) = work.next().await {
        samples[i] = Some(s);
    }
    Ok(samples)
}

#[derive(Serialize)]
pub struct Comparison {
    serial: Vec<Option<Sample>>,
    parallel: Vec<Option<Sample>>,
}

async fn compare(
    input: &str,
    concurrency: usize,
    writes: bool,
    http1: bool,
) -> Result<Comparison, String> {
    if !(2..=16).contains(&concurrency) {
        return Err("并发数需在 2 到 16 之间。".into());
    }
    let requests = parse(input)?;
    if !writes && !requests.iter().any(Request::read_only) {
        return Err("没有可执行的读取类请求。".into());
    }
    let budget = Duration::from_secs(90);
    let serial = round(&requests, 1, writes, http1, None, budget).await?;
    let parallel = round(&requests, concurrency, writes, http1, Some(&serial), budget).await?;
    Ok(Comparison { serial, parallel })
}

#[cfg(feature = "desktop")]
#[derive(Default)]
pub struct Active(pub std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>);

#[cfg(feature = "desktop")]
#[tauri::command]
pub async fn run_http(
    input: String,
    concurrency: usize,
    writes: bool,
    http1: bool,
    state: tauri::State<'_, crate::update::Updater>,
    active: tauri::State<'_, Active>,
) -> Result<Comparison, String> {
    let _busy = state
        .busy
        .try_lock()
        .map_err(|_| "其他检查或升级正在运行。")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    *active.0.lock().unwrap() = Some(tx);
    let result = tokio::select! {
        _=rx => Err("已停止，已发出的请求可能仍在服务端执行。".into()),
        result=compare(&input,concurrency,writes,http1)=>result,
    };
    active.0.lock().unwrap().take();
    result
}

#[cfg(feature = "desktop")]
#[tauri::command]
pub fn cancel_http(active: tauri::State<'_, Active>) {
    if let Some(tx) = active.0.lock().unwrap().take() {
        let _ = tx.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_multiline_and_redacted_preview() {
        let input = r#"curl 'https://example.test/a?sign=hidden&x=2' \
          -H 'authorization: Bearer private' -b 'session=secret; user=a' --compressed;
          curl "https://example.test/b" --data-raw '{"text":"a; curl other"}'
          curl.exe ^"https://example.test/c^" ^
          -H ^"accept: application/json^""#;
        let requests = parse(input).unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].headers[COOKIE], "session=secret; user=a");
        assert_eq!(requests[0].url.query(), Some("sign=hidden&x=2"));
        assert_eq!(requests[1].method, Method::POST);
        assert_eq!(
            requests[1].body.as_deref(),
            Some(r#"{"text":"a; curl other"}"#)
        );
        assert!(!requests[1].read_only());
        assert_eq!(requests[2].headers["accept"], "application/json");
        let public = serde_json::to_string(&preview_http(input.into()).unwrap()).unwrap();
        for s in ["secret", "hidden", "private", "curl other"] {
            assert!(!public.contains(s));
        }
    }

    #[test]
    fn escaped_payloads_remain_literal() {
        let items = parse(
            r#"curl 'https://example.test/a' --data-raw $'a\r\nb\'s; curl $(value)'
curl https://example.test/b -H 'user-agent: test'"#,
        )
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].body.as_deref(), Some("a\r\nb's; curl $(value)"));
        assert!(!items[0].read_only());
    }

    #[test]
    fn reject_shell_files_ambiguous_targets_and_unbounded_batches() {
        for input in [
            "curl file:///tmp/data",
            "curl https://user:pass@example.test",
            "curl https://a https://b",
            "curl https://a; echo ok",
            "curl https://a | sh",
            "curl https://a -d @file",
            "curl https://a -k",
            "curl https://a -H 'Host: other'",
            "curl https://a -H 'x: first\nother: value'",
            "curl 'https://a",
            "curl https://a --config file",
            "curl https://a --next https://b",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
        assert!(parse(&"curl https://example.test\n".repeat(101)).is_err());
        assert!(parse(&"a".repeat(MAX_INPUT + 1)).is_err());
        for opt in [
            "-X DELETE",
            "-X GET --data-raw foo",
            "-H 'X-HTTP-Method-Override: PUT'",
        ] {
            assert!(!parse(&format!("curl https://example.test {opt}")).unwrap()[0].read_only());
        }
    }

    #[tokio::test]
    async fn round_deadline_keeps_headers_and_prevents_unsafe_replay() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = parse(&format!(
            "curl http://{addr}/slow -d x=1; curl http://{addr}/later; curl http://{addr}/write -d x=2"
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut method = [0; 4];
            socket.read_exact(&mut method).await.unwrap();
            assert_eq!(&method, b"POST");
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\npartial")
                .await
                .unwrap();
            // Hold the last byte until the round expires.
            (listener, socket)
        });
        let budget = Duration::from_secs(1);
        let serial = round(&requests, 1, true, true, None, budget).await.unwrap();
        let (listener, _socket) = tokio::time::timeout(budget, server).await.unwrap().unwrap();
        let slow = serial[0].as_ref().unwrap();
        assert_eq!(slow.status, Some(200));
        assert!(slow.headers_ms.is_some() && slow.timed_out);
        assert!(slow.elapsed_ms.unwrap() >= 900);
        let parallel = round(&requests, 2, true, true, Some(&serial), budget)
            .await
            .unwrap();
        for s in serial[1..].iter().chain(&parallel) {
            let sample = s.as_ref().unwrap();
            assert!(sample.start_ms.is_none() && sample.elapsed_ms.is_none());
            assert!(sample.error.is_some() && !sample.timed_out);
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn compare_local_serial_and_parallel_without_replaying_writes() {
        use axum::{
            http::StatusCode,
            response::Redirect,
            routing::{get, post},
            Router,
        };
        use std::sync::{
            atomic::{AtomicUsize, Ordering::SeqCst},
            Arc,
        };
        let reads = Arc::new(AtomicUsize::new(0));
        let writes = Arc::new(AtomicUsize::new(0));
        let count = reads.clone();
        let changes = writes.clone();
        let gate = Arc::new(tokio::sync::Barrier::new(2));
        let app = Router::new()
            .route(
                "/read",
                get(move |headers: HeaderMap| {
                    let (counter, gate) = (count.clone(), gate.clone());
                    async move {
                        assert_eq!(headers[COOKIE], "id=private");
                        let n = counter.fetch_add(1, SeqCst);
                        if n >= 2 {
                            tokio::time::timeout(Duration::from_secs(3), gate.wait())
                                .await
                                .unwrap();
                        }
                        if n == 3 {
                            StatusCode::TOO_MANY_REQUESTS
                        } else {
                            StatusCode::OK
                        }
                    }
                }),
            )
            .route("/redirect", get(|| async { Redirect::temporary("/write") }))
            .route(
                "/write",
                post(move |body: String| {
                    let changes = changes.clone();
                    async move {
                        assert_eq!(body, "x=1");
                        changes.fetch_add(1, SeqCst);
                        StatusCode::NO_CONTENT
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let read = format!("curl 'http://{addr}/read?token=hidden' -b 'id=private'");
        let write = format!("curl http://{addr}/write --data-raw 'x=1'");
        let input = format!("{read};{write}\n{read}\ncurl http://{addr}/redirect");
        assert!(compare(&input, 17, false, false).await.is_err());
        assert!(compare(&write, 2, false, false).await.is_err());
        let result = compare(&input, 2, false, true).await.unwrap();
        assert_eq!(reads.load(SeqCst), 4);
        assert_eq!(writes.load(SeqCst), 0);
        for round in [&result.serial, &result.parallel] {
            assert!(round[1].is_none());
            assert_eq!(round[3].as_ref().unwrap().status, Some(307));
        }
        assert_eq!(
            result
                .serial
                .iter()
                .flatten()
                .filter(|s| s.status == Some(200))
                .count(),
            2
        );
        assert_eq!(
            result
                .parallel
                .iter()
                .flatten()
                .filter(|s| s.status == Some(429))
                .count(),
            1
        );
        let encoded = serde_json::to_string(&result).unwrap();
        assert!(!encoded.contains("hidden") && !encoded.contains("private"));
        let result = compare(&write, 2, true, false).await.unwrap();
        assert_eq!(result.parallel[0].as_ref().unwrap().status, Some(204));
        assert_eq!(writes.load(SeqCst), 2);
        server.abort();
    }
}
