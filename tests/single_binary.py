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

    request = dict(url=url.split("/app")[0], stream_key="app/hidden-stream?sign=hidden-token", original=False, confirmed=False, network={"trace_index":1})
    assert invoke(["--diagnostic-worker"], b"{invalid").returncode == 2
    for args, data, expected in [
        (["--diagnostic-worker"], json.dumps(request).encode(), 0),
        (["check", "--dry-run", "--json", "-", url], b"", 1),
    ]:
        res = invoke(args, data)
        assert res.returncode == expected, (res.returncode, res.stderr)
        if args[0]=="--diagnostic-worker":
            assert b"hidden-stream" not in res.stdout and b"hidden-token" not in res.stdout
        assert json.loads(res.stdout)["failure_code"] == "CLOSED_UNVERIFIED"
    assert invoke(["rules", "list"]).returncode == 0
    log = Path(tmp, "rtmp-check", "logs", "diagnostic.log").read_text(encoding="utf8")
    for event in ("BAD_REQUEST","CLOSED_UNVERIFIED","WORKER_FINISHED"):
        assert event in log
    for private in ("hidden-stream","hidden-token","127.0.0.1","rtmp://"):
        assert private not in log
    print("Single executable, failure recovery, CLI and redacted diagnostic log OK")
