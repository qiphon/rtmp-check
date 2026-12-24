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
        if args[0]=="--diagnostic-worker":
            assert b"hidden-stream" not in res.stdout and b"hidden-token" not in res.stdout
        assert json.loads(res.stdout)["failure_code"] == "CLOSED_UNVERIFIED"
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
    print("Single executable, failure recovery, CLI and isolated redacted logs OK")
