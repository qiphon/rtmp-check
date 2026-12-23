"""Exercise CLI route evidence using an isolated fake engine and a real local UDP traceroute."""
import json
from pathlib import Path
import os
import shutil
import socket
import subprocess
import tempfile


def check(path, *args):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        url = f"rtmp://127.0.0.1:{port}/secret/app?sign=private"
        result = subprocess.run(
            ["target/debug/rtmp-check", "check", url, "--dry-run", "--nexttrace-path", path,
             "--json", "-", *args], capture_output=True, timeout=18)
    assert result.returncode == 1, result
    report = json.loads(result.stdout)
    assert report["failure_code"] == "CLOSED_UNVERIFIED"
    assert "private" not in str(report)
    return next(x for x in report["evidence"] if x["type"] == "route")


with tempfile.TemporaryDirectory() as d:
    exe = Path(d) / "nexttrace"
    exe.write_text("""#!/usr/bin/env python3
import sys
assert sys.argv[-1]=='127.0.0.1'
assert all('secret' not in a and 'private' not in a for a in sys.argv)
assert '--tcp' in sys.argv and '--port' in sys.argv
assert '--mtr' in sys.argv and '5' in sys.argv
assert 'disable-geoip' in sys.argv
print("1|*||||||||||")
for t in (1,2,3,4):
    print(f"1|127.0.0.1||{t}||||||||")
""")
    exe.chmod(0o700)
    route = check(str(exe), "--mtr", "--trace", "tcp")
    assert route["engine"] == "NextTrace" and route["reached"], route
    assert route["hops"][0]["loss_pct"] == 20
    assert route["hops"][0]["avg_ms"] == 2.5
    if shutil.which("traceroute"):
        route = check(str(exe) + ".absent", "--trace", "udp")
        assert route["engine"] == "traceroute" and route["reached"], route
    if os.getenv("NEXTTRACE_TEST"):
        route = check(os.environ["NEXTTRACE_TEST"], "--mtr", "--trace", "icmp")
        print(route)
        assert route["engine"] == "NextTrace" and route["reached"]
