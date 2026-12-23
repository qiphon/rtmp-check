"""Exercise the production CLI with a local FFmpeg RTMP listener only."""
import gzip
import hashlib
import json
import os
import sys
import socket
import select
import subprocess
import tempfile
from pathlib import Path


def read_exact(conn, n):
    out = bytearray()
    while len(out) < n:
        data = conn.recv(n - len(out))
        assert data
        out.extend(data)
    return out


def relay_publish(listener, receiver_address):
    """Forward one publish and record only the first RTMP commands on loopback."""
    capture = bytearray()
    with listener.accept()[0] as client, socket.create_connection(receiver_address, 5) as server:
        peers = {client: server, server: client}
        while True:
            ready, _, _ = select.select(list(peers), [], [], 8)
            assert ready, "Publish stalled"
            for source in ready:
                data = source.recv(16384)
                if not data:
                    return bytes(capture)
                if source is client and len(capture) < 8192:
                    capture.extend(data)
                peers[source].sendall(data)


def verify_publish(data, endpoint):
    # AMF0 strings in the initial connect and publish messages.
    def string(value):
        value = value.encode()
        return b"\x02" + len(value).to_bytes(2, "big") + value
    commands = data[3073:]  # C0, C1, C2
    assert b"app" + string("live?token=ABC") in commands
    assert b"tcUrl" + string(endpoint) in commands
    publish = commands.split(string("publish"), 1)[1]
    assert string("nested/room?sign=A+B+C") + string("live") in publish[:100]


with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
    embedded = "--embedded" in sys.argv
    program = Path("target", "release" if embedded else "debug",
                   "rtmp-check.exe" if os.name == "nt" else "rtmp-check").resolve()
    env = os.environ.copy()
    ffmpeg, ffprobe = "ffmpeg", "ffprobe"
    if embedded:
        # Use a separate copy for the receiver. The app runs from an empty
        # directory without PATH and must unpack its own tools.
        def reference(tool):
            name = tool + (".exe" if os.name == "nt" else "")
            path = Path(tmp, name)
            data = gzip.decompress(Path("media-bin", tool + ".gz").read_bytes())
            assert hashlib.sha256(data).hexdigest() == Path("media-bin", tool + ".sha256").read_text().strip()
            path.write_bytes(data)
            path.chmod(0o700)
            return str(path)
        ffmpeg, ffprobe = reference("ffmpeg"), reference("ffprobe")
        protocols = subprocess.check_output([ffmpeg, "-hide_banner", "-protocols"]).decode()
        assert {"rtmp", "rtmps"} <= set(protocols.split("Output:")[-1].split())
        scratch = Path(tmp, "empty")
        scratch.mkdir()
        env.update(PATH="", TMPDIR=str(scratch), TEMP=str(scratch), TMP=str(scratch))
    clip = Path(tmp) / "clip.mp4"
    subprocess.run([ffmpeg, "-loglevel", "error", "-f", "lavfi", "-i",
                    "testsrc2=size=160x90:rate=15", "-c:v", "libx264",
                    "-t", "1", str(clip)], check=True)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    listener.settimeout(5)
    endpoint = f"rtmp://127.0.0.1:{listener.getsockname()[1]}/live?token=ABC"
    with socket.socket() as port:
        port.bind(("127.0.0.1", 0))
        receiver_address = port.getsockname()
    url = f"rtmp://127.0.0.1:{receiver_address[1]}/live/room"
    with subprocess.Popen([str(program), "check", endpoint, "--stream-key", "nested/room?sign=A%2BB+C", "--yes",
                           "--allow-push-original", "--input", str(clip),
                           "--json", "-"], stdout=subprocess.PIPE, env=env,
                          cwd=scratch if embedded else None) as cli:
        listener.accept()[0].close()
        with listener.accept()[0] as conn:
            conn.settimeout(5)
            c = read_exact(conn, 1537)

            with subprocess.Popen([ffmpeg, "-v", "error", "-listen", "1",
                                   "-i", url, "-c", "copy", "-y", str(Path(tmp)/"out.flv")]) as receiver:
                try:
                    import time
                    time.sleep(0.5)
                    conn.sendall(bytes([3]) + bytes(1536) + c[1:])
                    read_exact(conn, 1536)
                    capture = relay_publish(listener, receiver_address)
                    report = json.loads(cli.communicate(timeout=25)[0])
                    assert report["stream_name"] == "***"
                    assert all(s not in str(report) for s in ["nested/room", "token=ABC", "sign=A"])
                    assert report["checks"][3]["status"] == "PASS", report
                    verify_publish(capture, endpoint)
                    assert report["overall"] == "PASS_WITH_WARNINGS", report
                    assert "MEDIA_NO_AUDIO" in report["warning_codes"]
                    assert cli.returncode == 0
                    receiver.wait(5)
                    assert (Path(tmp)/"out.flv").stat().st_size > 1024
                    info = json.loads(subprocess.check_output([ffprobe, "-v", "error", "-show_streams", "-of", "json", str(Path(tmp)/"out.flv")]))
                    assert {"h264","aac"} <= {s["codec_name"] for s in info["streams"]}
                    subprocess.run([ffmpeg, "-v", "error", "-xerror", "-i", str(Path(tmp)/"out.flv"), "-f", "null", "-"], check=True)
                    if embedded:
                        assert not list(scratch.glob("rtmp-check-*")), "temporary tools left behind"
                    print("Loopback publish and media check passed")
                finally:
                    receiver.kill()
