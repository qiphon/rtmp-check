"""Run the actual packaged GUI binary in worker and CLI mode without a display."""
import json
import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

binary = Path("target", sys.argv[1], "rtmp-check.exe" if os.name == "nt" else "rtmp-check").resolve()
with tempfile.TemporaryDirectory() as tmp, socket.socket() as sock:
    env = dict(os.environ, XDG_STATE_HOME=tmp, LOCALAPPDATA=tmp)
    sock.bind(("127.0.0.1", 0))
    url = f"rtmp://127.0.0.1:{sock.getsockname()[1]}/app/hidden-stream?sign=hidden-token"

    def invoke(args, data=b""):
        return subprocess.run([binary, *args], env=env, cwd=tmp, input=data, capture_output=True, timeout=15)

    log = Path(tmp, "rtmp-check", "logs", "diagnostic.log")
    backup = log.with_name("diagnostic.previous.log")
    exported = log.with_name("report.json")
    log.parent.mkdir(parents=True)
    exported.write_text("{}")

    def events():
        text = log.read_text(encoding="utf8")
        for private in ("hidden-stream", "hidden-token", "127.0.0.1", "rtmp://"):
            assert private not in text
        assert not backup.exists() and exported.read_text() == "{}"
        return [json.loads(line)["event"]["code"] for line in text.splitlines()]

    request = dict(url=url.split("/app")[0], stream_key="app/hidden-stream?sign=hidden-token", original=False, confirmed=False, network={"trace_index":1})
    backup.write_text("old backup")
    log.write_text("old log")
    assert invoke(["--diagnostic-worker"], b"{invalid").returncode == 2
    assert events() == ["WORKER_START", "BAD_REQUEST"]
    for args, data, expected in [
        (["--diagnostic-worker"], json.dumps(request).encode(), 0),
        (["check", "--dry-run", "--json", "-", url], b"", 1),
    ]:
        backup.write_text("old backup")
        res = invoke(args, data)
        assert res.returncode == expected, (res.returncode, res.stderr)
        assert b"hidden-stream" not in res.stdout and b"hidden-token" not in res.stdout
        report = json.loads(res.stdout)
        assert report["failure_code"] == "CLOSED_UNVERIFIED"
        assert report["stream_name"] == "***" and report["push_url"] == url.split("/app")[0] + "/***"
        codes = events()
        assert "BAD_REQUEST" not in codes and "CLOSED_UNVERIFIED" in codes
        assert codes.count("PRECHECK") == 1
        if args[0] == "--diagnostic-worker":
            assert codes[0] == "WORKER_START" and codes[-1] == "WORKER_FINISHED"
        else:
            assert "WORKER_START" not in codes and "WORKER_FINISHED" not in codes
    before = log.read_bytes()
    assert invoke(["rules", "list"]).returncode == 0
    assert log.read_bytes() == before

    config = Path(tmp, "settings.json")
    login = dict(push_url=url, username="hidden-user", password="hidden-password")
    independent = url.replace("hidden-stream", "test-stream")
    # Conflicting modes and accidental credential reuse must fail before
    # any connection attempt, even with noninteractive confirmation.
    for settings, flags in [
        (dict(push_url=url, test_url=independent), ["--allow-push-original"]),
        (dict(push_url=url, allow_push_original=True), ["--test-stream", "test"]),
        (dict(push_url=url, test_stream="test"), ["--test-url", independent]),
        (login, ["--allow-push-original", "--stream-key", "different"]),
        (login, ["--allow-push-original", "--username", "different"]),
        (login, ["--test-url", independent]),
        (login, ["--allow-push-original", "--resolver", "127.0.0.1"]),
        (dict(push_url=url.split("/hidden")[0], stream_key="hidden-stream"),
         ["--allow-push-original", "--resolver", "127.0.0.1"]),
    ]:
        config.write_text(json.dumps(settings), encoding="utf8")
        res = invoke(["check", "--config", config, "--trace", "off", "--json", "-", "--yes", *flags])
        assert res.returncode == 2 and not res.stdout
        for secret in (b"hidden-user", b"hidden-password", b"hidden-stream", b"hidden-token"):
            assert secret not in res.stderr
    assert log.read_bytes() == before

    probe = Path(tmp, "probe.json")
    states = dict(listener="bound", loopback="OPEN", lan="OPEN")
    observation = dict(states, stream_key="hidden-stream", tests=[{"token": "hidden-token"}])
    probe.write_text(json.dumps(dict(
        target=f"127.0.0.1:{sock.getsockname()[1]}", server_agent=observation
    )), encoding="utf8")
    config.write_text(json.dumps(login), encoding="utf8")
    res = invoke(["check", "--config", config, "--dry-run", "--trace", "off",
                  "--fill-probe-result", probe, "--json", "-"])
    assert res.returncode == 1
    report = json.loads(res.stdout)
    assert report["probe_result"]["server_agent"] == states
    assert any(e["type"] == "comparison" and e["observations"]["server_agent"] == states
               for e in report["evidence"])
    for secret in (b"hidden-user", b"hidden-password", b"hidden-stream", b"hidden-token"):
        assert secret not in res.stdout + res.stderr
    print("Single executable, failure recovery, CLI and isolated redacted logs OK")
