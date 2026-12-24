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


def verify_publish(data, endpoint, full):
    # AMF0 strings in the initial connect and publish messages.
    def string(value):
        value = value.encode()
        return b"\x02" + len(value).to_bytes(2, "big") + value
    commands = data[3073:]  # C0, C1, C2
    # The first AMF command uses type-0 headers. Reassemble the initial
    # 128-byte RTMP chunks before checking fields that straddle a boundary.
    assert commands[0] == 3 and commands[7] == 20
    remaining = int.from_bytes(commands[4:7], "big")
    offset = 12
    connect = bytearray()
    while remaining:
        size = min(128, remaining)
        connect.extend(commands[offset:offset+size])
        offset += size
        remaining -= size
        if remaining:
            assert commands[offset] == 0xc3
            offset += 1
    assert b"app" + string("live" if full else "live?token=ABC") in connect
    assert b"tcUrl" + string(endpoint) in connect
    publish = commands.split(string("publish"), 1)[1]
    assert string("room?sign=ABC" if full else "nested/room?sign=A+B+C") + string("live") in publish[:100]


with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
    embedded = "--embedded" in sys.argv
    full = "--worker" in sys.argv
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
    command = [str(program), "check", endpoint, "--stream-key", "nested/room?sign=A%2BB+C", "--yes",
               "--allow-push-original", "--input", str(clip), "--json", "-"]
    if full:
        command = [str(program), "--diagnostic-worker"]
        endpoint = endpoint.split("?")[0]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env,
                          cwd=scratch if embedded else None) as cli:
        if full:
            request = dict(url=endpoint+"/room?sign=ABC", original=True, confirmed=True, input=str(clip))
            cli.stdin.write(json.dumps(request).encode())
        cli.stdin.close()
        cli.stdin = None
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
                    assert report["stream_name"] == ("room" if full else "***")
                    assert all(s not in str(report) for s in ["nested/room", "token=ABC", "sign=A"])
                    assert report["checks"][3]["status"] == "PASS", report
                    detail = next(e for e in report["evidence"] if e["type"]=="ffmpeg")
                    assert detail["complete"] and detail["frames"] == 75 and detail["source"] == "test-card", detail
                    assert 2900 <= detail["elapsed_ms"] <= 3100
                    assert [e["protocol"] for e in report["evidence"] if e["type"]=="route"] == ["icmp","tcp","udp"]
                    verify_publish(capture, endpoint, full)
                    assert report["overall"] == "PASS_WITH_WARNINGS", report
                    assert "MEDIA_NO_AUDIO" in report["warning_codes"]
                    assert cli.returncode == 0
                    receiver.wait(5)
                    assert (Path(tmp)/"out.flv").stat().st_size > 1024
                    info = json.loads(subprocess.check_output([ffprobe, "-v", "error", "-count_frames", "-show_streams", "-of", "json", str(Path(tmp)/"out.flv")]))
                    video = next(s for s in info["streams"] if s["codec_type"] == "video")
                    assert (video["width"],video["height"],int(video["nb_read_frames"])) == (640,360,75), video
                    assert {"h264","aac"} <= {s["codec_name"] for s in info["streams"]}
                    subprocess.run([ffmpeg, "-v", "error", "-xerror", "-i", str(Path(tmp)/"out.flv"), "-f", "null", "-"], check=True)
                    if embedded:
                        assert not list(scratch.glob("rtmp-check-*")), "temporary tools left behind"
                    print("Loopback publish and media check passed")
                finally:
                    receiver.kill()

# Also cover the real desktop worker boundary and a full signed URL.
if not full:
    subprocess.run([sys.executable, __file__, *sys.argv[1:], "--worker"], check=True)
