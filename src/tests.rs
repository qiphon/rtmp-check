use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
fn opts(url: &str) -> Options {
    Options {
        push_url: url.into(),
        ..Default::default()
    }
}
#[test]
fn url_and_signature() {
    for s in [
        "http://h/a/b",
        "rtmp:///a/b",
        "rtmp://h/live",
        "rtmp://user:pw@h/a/b",
        "rtmp://h/a/b#k",
    ] {
        assert!(parse(s).is_err(), "{s}")
    }
    let mut o = opts("rtmps://[::1]/app/key?sign=foo%2Bbar");
    assert!(!o.wants_push());
    let t = target(&o).unwrap();
    assert_eq!(t.port, 443);
    assert_eq!(t.host, "::1");
    assert_eq!(t.raw, o.push_url);
    assert!(!t.masked.contains("foo"));
    o.test_stream = Some("key".into());
    assert!(target(&o).is_err());
    o.test_stream = Some("test".into());
    assert_eq!(
        target(&o).unwrap().raw,
        "rtmps://[::1]/app/test?sign=foo%2Bbar"
    );
    o.no_push = true;
    assert!(!o.wants_push())
}
#[tokio::test]
async fn expiry_and_redaction() {
    for (q, code) in [
        ("txSecret=hidden", "AUTH_PARAM_MISSING"),
        ("txTime=00000001&txSecret=hidden", "AUTH_EXPIRED"),
        ("expires=2000-01-01T00:00:00Z", "AUTH_EXPIRED"),
    ] {
        let r = diagnose(opts(&format!("rtmp://host/app/s?{q}")), &builtin()).await;
        assert_eq!(r["failure_code"], code);
        assert!(!r.to_string().contains("hidden"));
        assert_eq!(r["checks"][1]["status"], "SKIP")
    }
}
#[test]
fn network_comparisons() {
    for (p, filtered, want) in [
        (json!({}), false, "CLOSED_UNVERIFIED"),
        (
            json!({"server_agent":{"listener":"bound","loopback":"OPEN","lan":"OPEN"}}),
            false,
            "CLOSED_UNVERIFIED",
        ),
        (
            json!({"server_agent":{"listener":"loopback","loopback":"OPEN","lan":"CLOSED"}}),
            false,
            "BIND_LOCALHOST_ONLY",
        ),
        (
            json!({"server_agent":{"listener":"none","loopback":"CLOSED","lan":"CLOSED"}}),
            false,
            "PORT_NOT_LISTENING",
        ),
        (
            json!({"subnet_probe":"OPEN","public_probe":"FILTERED"}),
            true,
            "SECURITY_GROUP_BLOCKED",
        ),
        (
            json!({"server_agent":{"lan":"OPEN"},"subnet_probe":"FILTERED"}),
            true,
            "HOST_FIREWALL_BLOCKED",
        ),
    ] {
        assert_eq!(net::refine("CLOSED_UNVERIFIED", &p, filtered), want)
    }
}
#[test]
fn rules_safety() {
    let rules = builtin();
    for (line, c) in [
        ("404 auth", "UNKNOWN"),
        ("401", "UNKNOWN"),
        ("403 signature denied", "AUTH_FAILED"),
        ("stream already publishing", "STREAM_NAME_CONFLICT"),
        ("publish rejected", "SERVER_REJECTED"),
    ] {
        assert_eq!(rules.classify(line), c)
    }
    let mut bad = rules.raw;
    bad["rules"][0]["regex"] = json!(["("]);
    assert!(media::Rules::parse(&bad.to_string()).is_none())
}
#[test]
fn codecs() {
    let data = json!({"streams":[{"codec_type":"video","codec_name":"hevc","bit_rate":"N/A"},{"codec_type":"video","codec_name":"h264"}]});
    let (_, codes) = media::assess(data, &Options::default()).unwrap();
    for c in [
        "MEDIA_CODEC_INVALID",
        "MEDIA_MULTIPLE_VIDEO",
        "MEDIA_BITRATE_UNKNOWN",
        "MEDIA_NO_AUDIO",
    ] {
        assert!(codes.contains(&c))
    }
}
async fn mock(version: u8, length: usize) -> (Options, tokio::task::JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let o = opts(&format!(
        "rtmp://{}/live/demo?sign=private",
        l.local_addr().unwrap()
    ));
    let h = tokio::spawn(async move {
        drop(l.accept().await.unwrap());
        let (mut s, _) = l.accept().await.unwrap();
        let mut c = [0; 1537];
        s.read_exact(&mut c).await.unwrap();
        assert_eq!(c[0], 3);
        s.write_all(&[version]).await.unwrap();
        if version == 3 {
            let mut response = vec![9; length];
            if length == 3072 {
                response[1536..].copy_from_slice(&c[1..]);
            }
            for part in response.chunks(107) {
                s.write_all(part).await.unwrap()
            }
            if length == 3072 {
                let mut echo = [0; 1536];
                s.read_exact(&mut echo).await.unwrap();
                assert_eq!(echo, [9; 1536])
            }
        }
    });
    (o, h)
}
#[tokio::test]
async fn handshake_and_short_reads() {
    for (ver, len, expected) in [(3, 3072, "INCONCLUSIVE"), (2, 0, "FAIL"), (3, 1900, "FAIL")] {
        let (mut o, h) = mock(ver, len).await;
        o.allow_push_original = true;
        let r = diagnose(o, &builtin()).await;
        h.await.unwrap();
        assert_eq!(r["overall"], expected);
        assert_eq!(r["checks"][3]["status"], "SKIP");
        assert!(!r.to_string().contains("private"));
        if expected == "FAIL" {
            assert_eq!(r["failure_code"], "RTMP_HANDSHAKE_FAILED")
        }
    }
}
#[tokio::test]
async fn deadline() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut o = opts(&format!("rtmp://{}/live/test", l.local_addr().unwrap()));
    o.global_timeout = 1;
    let r = diagnose(o, &builtin()).await;
    assert_eq!(r["failure_code"], "DIAG_TIMEOUT")
}
#[tokio::test]
async fn multiple_errors() {
    let mut o = opts("http://invalid");
    o.input = Some("missing.mp4".into());
    let r = diagnose(o, &builtin()).await;
    assert_eq!(r["failure_codes"], json!(["URL_INVALID", "INPUT_INVALID"]));
    assert_eq!(r["failed_stage"], "A")
}

#[tokio::test]
async fn ffmpeg_missing() {
    let (mut o, h) = mock(3, 3072).await;
    o.ffmpeg_path = "/missing/path/rtmp-check-ffmpeg".into();
    o.allow_push_original = true;
    o.yes = true;
    let r = diagnose(o, &builtin()).await;
    h.await.unwrap();
    assert_eq!(r["failure_code"], "FFMPEG_NOT_FOUND");
    assert_eq!(r["failed_stage"], "D");
    assert_eq!(r["checks"][4]["status"], "SKIP");
}

#[tokio::test]
async fn ipv6_and_refused() {
    let Ok(listener) = TcpListener::bind("[::1]:0").await else {
        return;
    };
    let address = listener.local_addr().unwrap();
    assert_eq!(net::tcp(address, 1).await["state"], "OPEN");
    drop(listener.accept().await.unwrap());
    drop(listener);
    assert_eq!(net::tcp(address, 1).await["state"], "CLOSED");
}

#[tokio::test]
async fn server_diagnosis_degrades() {
    let (mut o, h) = mock(3, 3072).await;
    o.mode = "server_agent".into();
    o.no_push = true;
    o.server_api_url = Some("http://127.0.0.1:1/".into());
    let r = diagnose(o, &builtin()).await;
    h.await.unwrap();
    assert_eq!(r["checks"][5]["code"], "SERVER_DIAG_UNAVAILABLE");
    assert_eq!(r["overall"], "INCONCLUSIVE");
}

#[test]
fn split_address_and_key() {
    for (address, key, expected) in [
        (
            "push.example.org",
            "room",
            "rtmp://push.example.org/live/room",
        ),
        (
            "push.example.org:1936",
            "/show/room",
            "rtmp://push.example.org:1936/show/room",
        ),
        (
            "rtmps://push.example.org/app/",
            "/room?sign=A%2FB+1",
            "rtmps://push.example.org/app/room?sign=A%2FB+1",
        ),
        (
            "rtmp://[::1]:1936/live?txSecret=%2B",
            "room?txTime=FFFFFFFF",
            "rtmp://[::1]:1936/live/room?txSecret=%2B&txTime=FFFFFFFF",
        ),
    ] {
        let t = local_target(address, Some(key)).unwrap();
        assert_eq!(t.raw, expected);
        assert_eq!(t.display_stream(), "***");
        assert!(!t.masked.contains("room"));
    }
    for key in [
        "?sign=abc",
        "../room",
        "%2e%2e/room",
        "rtmp://other/live/room",
        "foo#bar",
    ] {
        assert!(local_target("host", Some(key)).is_err());
    }
    let mut o = opts("push.example.org");
    o.stream_key = Some("room".into());
    o.test_url = Some("rtmp://push.example.org/live/room".into());
    assert!(target(&o).is_err())
}
#[tokio::test]
async fn endpoint_only_can_handshake_but_never_publish() {
    for suffix in ["", "/live", "/live/"] {
        let (mut o, h) = mock(3, 3072).await;
        let addr = o.push_url.split('/').nth(2).unwrap();
        o.push_url = format!("{addr}{suffix}");
        o.allow_push_original = true;
        o.yes = true;
        let r = diagnose(o, &builtin()).await;
        h.await.unwrap();
        assert_eq!(r["checks"][2]["status"], "PASS");
        assert_eq!(r["checks"][3]["status"], "SKIP");
        assert!(r["stream_name"].is_null());
        assert_eq!(r["overall"], "INCONCLUSIVE");
    }
    assert_eq!(target(&opts("push.example.org")).unwrap().port, 1935);
    assert_eq!(target(&opts("rtmps://push.example.org")).unwrap().port, 443);
}

#[test]
fn obs_separates_connection_and_publish_parameters() {
    let server = "rtmps://[::1]:443/team/live?token=abc%2B";
    let mut o = opts(server);
    o.stream_key = Some("group/room?sign=A%2BB+C%252B".into());
    let t = target(&o).unwrap();
    let split = t.publish.as_ref().unwrap();
    assert_eq!(split.tc_url, server);
    assert_eq!(split.app, "team/live?token=abc%2B");
    assert_eq!(split.playpath, "group/room?sign=A+B+C%2B");
    assert!(!t.masked.contains("room"));
    assert!(!t.masked.contains("token"));
    o.test_stream = Some("check".into());
    let t = target(&o).unwrap();
    assert_eq!(t.display_stream(), "***");
    let split = t.publish.unwrap();
    assert_eq!(split.tc_url, server);
    assert_eq!(split.playpath, "group/check?sign=A+B+C%2B");
    let simple = local_target("host", Some("app/room")).unwrap();
    assert_eq!(simple.publish.unwrap().app, "app");
    assert!(local_target("host", Some("room%00")).is_err());
    let full = local_target("rtmp://host/live/room?sign=A%2BB+C", None).unwrap();
    let split = full.publish.as_ref().unwrap();
    assert_eq!(split.app, "live");
    assert_eq!(split.tc_url, "rtmp://host/live");
    assert_eq!(split.playpath, "room?sign=A+B+C");
    assert_eq!(full.raw, "rtmp://host/live/room?sign=A%2BB+C");
}

#[test]
fn obs_preserves_explicit_server_and_parses_keys() {
    for (server, key, app, tc_url, playpath) in [
        ("rtmp://h", "group/key", "", "rtmp://h", "group/key"),
        ("rtmp://h/", "key", "", "rtmp://h/", "key"),
        ("rtmp://h", "?slist=key.flv", "", "rtmp://h", "key.flv"),
        ("rtmp://h/live/", "key.flv", "live", "rtmp://h/live", "key"),
        (
            "rtmp://h/live/?token=X",
            "/room.flv?sign=A%2B",
            "live/?token=X",
            "rtmp://h/live/?token=X",
            "/room?sign=A+",
        ),
        ("h", "room.mp4", "live", "rtmp://h/live", "mp4:room"),
        ("h", "room.f4v", "live", "rtmp://h/live", "mp4:room"),
        ("h", "room.mp3", "live", "rtmp://h/live", "mp3:room"),
        ("h", "mp4:room.mp4", "live", "rtmp://h/live", "mp4:room.mp4"),
    ] {
        let t = local_target(server, Some(key)).unwrap();
        let p = t.publish.unwrap();
        assert_eq!(p.app, app);
        assert_eq!(p.tc_url, tc_url);
        assert_eq!(p.playpath, playpath);
        assert_eq!(t.stream, playpath.split('?').next().unwrap());
    }
    let t = parse("rtmps://h/live/sub/room.flv?sign=A%2BB").unwrap();
    assert_eq!(t.stream, "room");
    let p = t.publish.unwrap();
    assert_eq!(p.app, "live/sub");
    assert_eq!(p.tc_url, "rtmps://h/live/sub");
    assert_eq!(p.playpath, "room?sign=A+B");
}

#[test]
fn independent_test_compares_actual_publish_route() {
    let mut o = opts("rtmp://example.org/live?token=ABC");
    o.stream_key = Some("room+one?secret=X".into());
    for address in [
        "rtmp://example.org:1935/live/room+one.flv",
        "rtmps://example.org/live/room+one",
        "rtmp://example.org/live/room%2Bone?secret=Y",
        "rtmp://example.org/live/room+one%3Fsecret=Y",
        "rtmp://alias.example.org/live/room%2Bone.flv?secret=Z",
    ] {
        o.test_url = Some(address.into());
        assert!(target(&o).is_err(), "{address}");
        o.no_push = true;
        assert!(target(&o).is_ok());
        o.no_push = false;
    }
    for address in [
        "rtmp://example.org:1936/live/room+one",
        "rtmp://example.org/other/room+one",
        "rtmp://example.org/live/room%20one",
    ] {
        o.test_url = Some(address.into());
        assert!(target(&o).is_ok(), "{address}");
    }
    o.stream_key = Some("nested/room".into());
    o.test_url = Some("rtmp://example.org/live/nested/room.flv".into());
    assert!(target(&o).is_err());
    o.test_url = Some("rtmp://example.org/live/nested%2Froom".into());
    assert!(target(&o).is_err());
}

#[tokio::test]
async fn report_never_exposes_signed_path_or_key() {
    for (address, key) in [
        ("rtmp://h/private-app/secret-key?expires=1", None),
        ("rtmp://h/private-app", Some("secret-key?expires=1")),
    ] {
        let mut o = opts(address);
        o.stream_key = key.map(str::to_owned);
        let r = diagnose(o, &builtin()).await;
        assert_eq!(r["failure_code"], "AUTH_EXPIRED");
        assert_eq!(r["stream_name"], "***");
        assert_eq!(r["push_url"], "rtmp://h/***");
        assert!(!r.to_string().contains("private-app"));
        assert!(!r.to_string().contains("secret-key"));
    }
}

#[tokio::test]
async fn chain_only_never_reports_a_publish_rejection() {
    for reason in ["仅检查链路", "尚未确认", "已关闭", "预检模式"] {
        let (mut o, h) = mock(3, 3072).await;
        o.allow_push_original = reason != "仅检查链路";
        o.yes = reason != "尚未确认";
        o.no_push = reason == "已关闭";
        o.dry_run = reason == "预检模式";
        let r = diagnose(o, &builtin()).await;
        h.await.unwrap();
        assert_eq!(r["overall"], "INCONCLUSIVE");
        assert!(r["failure_code"].is_null());
        assert_eq!(r["checks"][3]["status"], "SKIP");
        assert_eq!(r["checks"][3]["code"], "PUSH_NOT_EXECUTED");
        assert!(r["checks"][3]["detail"].as_str().unwrap().contains(reason));
        assert!(!r.to_string().contains("private"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn all_routes_cover_each_address_and_keep_protocols_separate() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("trace");
    std::fs::write(
        &tool,
        r#"#!/bin/sh
for arg in "$@"; do addr=$arg; done
case "$*" in
  *--tcp*) ms=2 ;;
  *--udp*) ms=3 ;;
  *) ms=1 ;;
esac
echo "1|$addr||$ms||||||||"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut o = Options {
        trace: "all".into(),
        trace_index: 0,
        nexttrace_path: tool.to_string_lossy().into(),
        ..Default::default()
    };
    let ips = [
        "127.0.0.1:1935".parse().unwrap(),
        "[::1]:1935".parse().unwrap(),
    ];
    let results = route::batch(&ips, &o).await;
    assert_eq!(results.len(), 6);
    for (i, r) in results.iter().enumerate() {
        assert_eq!(r["target"], ips[i / 3].to_string());
        assert_eq!(r["protocol"], ["icmp", "tcp", "udp"][i % 3]);
        assert_eq!(r["hops"][0]["avg_ms"].as_f64(), Some((i % 3 + 1) as f64));
        assert_eq!(r["reached"], true);
    }
    o.trace_index = 2;
    let selected = route::batch(&ips, &o).await;
    assert_eq!(selected, results[3..]);
}

#[tokio::test]
async fn pinned_service_never_runs_client_probes() {
    let (mut o, h) = mock(3, 3072).await;
    o.trace = "all".into();
    o.pin = Some("127.0.0.1".parse().unwrap());
    let report = diagnose(o, &builtin()).await;
    h.await.unwrap();
    assert_eq!(report["checks"][2]["status"], "PASS");
    assert!(!report["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| matches!(
            e["type"].as_str(),
            Some("route" | "protocol_control" | "control_443")
        )));
}

#[test]
fn stability_requires_a_distinct_stream_and_limits() {
    let mut o = opts("rtmp://h/live");
    o.stability = true;
    o.test_url = Some("rtmp://h/live/test".into());
    assert!(target(&o).is_err());
    o.stream_key = Some("original".into());
    assert!(target(&o).is_ok() && o.valid_publish_settings());
    o.allow_push_original = true;
    assert!(!o.valid_publish_settings());
    o.allow_push_original = false;
    o.bitrate_kbps = 12001;
    assert!(!o.valid_publish_settings());
    o.bitrate_kbps = 3000;
    o.ip_family = "ipv4".into();
    o.bind_ip = Some("::1".parse().unwrap());
    assert!(!o.valid_publish_settings());
}

#[test]
fn server_activity_is_tied_to_the_publish_window() {
    for (active, during, status) in [
        (false, true, "WARN"),
        (true, true, "PASS"),
        (false, false, "PASS"),
        (true, false, "PASS"),
    ] {
        let mut report = Report {
            publish: None,
            probes: json!({}),
            v: json!({"checks":[null,null,null,null,null,null],"evidence":[],"warning_codes":[]}),
        };
        report.record_server(Some(json!({"type":"server","active":active})), during);
        assert_eq!(report.v["checks"][5]["status"], status);
        assert_eq!(report.v["evidence"][0]["during_publish"], during);
        assert_eq!(
            report.v["warning_codes"] == json!(["SERVER_INACTIVE"]),
            during && !active
        );
    }
}

#[test]
fn original_and_test_publish_are_mutually_exclusive() {
    let mut o = opts("rtmp://h/live/room");
    o.allow_push_original = true;
    assert!(o.valid_publish_settings());
    o.test_url = Some("rtmp://h/live/test".into());
    assert!(!o.valid_publish_settings());
    o.test_url = None;
    o.test_stream = Some("test".into());
    assert!(!o.valid_publish_settings());
}

#[test]
fn link_only_test_url_ignores_unused_original_key() {
    let mut o = opts("rtmp://h/live");
    o.stream_key = Some("../invalid".into());
    o.test_url = Some("rtmp://other/live/test".into());
    o.no_push = true;
    assert_eq!(target(&o).unwrap().host, "other");
    o.no_push = false;
    assert!(target(&o).is_err());
}

#[tokio::test]
async fn publish_dials_the_verified_node_without_resolving_the_hostname_again() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let mut o = opts(&format!(
        "rtmp://nonexistent.invalid:{}/live/room",
        endpoint.port()
    ));
    o.bind_ip = Some(endpoint.ip());
    let t = target(&o).unwrap();
    let echo = async {
        let (mut socket, peer) = listener.accept().await.unwrap();
        assert_eq!(peer.ip(), endpoint.ip());
        let mut c = [0; 1537];
        socket.read_exact(&mut c).await.unwrap();
        let mut s = [1; 1537];
        s[0] = 3;
        socket.write_all(&s).await.unwrap();
        let mut response = [0; 1536];
        socket.read_exact(&mut response).await.unwrap();
        assert_eq!(response, s[1..]);
        c[5..9].copy_from_slice(&123_u32.to_be_bytes());
        socket.write_all(&c[1..]).await.unwrap();
    };
    let connect = async {
        assert!(net::publish_socket(endpoint, &t, &o).await.is_ok());
    };
    timeout(sec(3), async {
        tokio::join!(echo, connect);
    })
    .await
    .unwrap();
}
