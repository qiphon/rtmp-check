"""Verify strict RTMPS validation without any external network connection."""
import json
from pathlib import Path
import socket
import ssl
import subprocess
import tempfile

with tempfile.TemporaryDirectory() as tmp, socket.socket() as server:
    key, cert = [str(Path(tmp) / name) for name in ("key.pem", "cert.pem")]
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048",
                    "-keyout", key, "-out", cert, "-days", "1", "-nodes",
                    "-subj", "/CN=localhost"], check=True, stderr=subprocess.DEVNULL)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    server.bind(("127.0.0.1", 0))
    server.settimeout(5)
    server.listen()
    url = f"rtmps://127.0.0.1:{server.getsockname()[1]}/live/test"
    with subprocess.Popen(["target/debug/rtmp-check", "check", "--dry-run", "--json", "-", url],
                          stdout=subprocess.PIPE) as cli:
        server.accept()[0].close()
        try:
            with ctx.wrap_socket(server.accept()[0], server_side=True):
                raise AssertionError("self-signed certificate was accepted")
        except ssl.SSLError:
            pass
        report = json.loads(cli.communicate(timeout=8)[0])
        assert report["failure_code"] == "RTMPS_CERT_INVALID", report
        assert report["checks"][3]["status"] == "SKIP"
        assert cli.returncode == 1
        print("Untrusted certificate rejected")
