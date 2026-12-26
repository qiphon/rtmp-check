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
    # The native publisher, like OBS, announces a 4 KiB chunk size first.
    assert commands[0] == 2 and commands[4:8] == b"\x00\x00\x04\x01"
    assert int.from_bytes(commands[12:16], "big") == 4096
    offset = 16
    invokes = []
    while offset + 12 <= len(commands):
        header = commands[offset:offset+12]
        assert header[0] >> 6 == 0  # fmt 0; these short commands fit one chunk
        size = int.from_bytes(header[4:7], "big")
        assert 0 < size <= 4096
        offset += 12
        if header[7] == 20:
            payload = commands[offset:offset+size]
            invokes.append(payload)
            if payload.startswith(string("publish")):
                break
        offset += size
    names = ["connect", "releaseStream", "FCPublish", "createStream", "publish"]
    assert len(invokes) == len(names)
    for message, name in zip(invokes, names):
        assert message.startswith(string(name)), name
    connect = invokes[0]
    assert b"app" + string("live" if full else "live?token=ABC") in connect
    assert b"tcUrl" + string(endpoint) in connect
    assert b"swfUrl" + string(endpoint) in connect
    assert b"flashVer" + string("FMLE/3.0 (compatible; FMSc/1.0)") in connect
    key = string("room?sign=ABC" if full else "nested/room?sign=A+B+C")
    assert key in invokes[1] and key in invokes[2]
    assert invokes[-1].endswith(key + string("live"))
    assert string("@setDataFrame") + string("onMetaData") in commands[offset+size:]


def verify_media(ffprobe, path, stability):
    info = json.loads(subprocess.check_output([
        ffprobe, "-v", "error", "-count_frames", "-show_streams", "-show_packets",
        "-of", "json", str(path)]))
    video = next(s for s in info["streams"] if s["codec_type"] == "video")
    audio = next(s for s in info["streams"] if s["codec_type"] == "audio")
    assert (video["codec_name"], audio["codec_name"]) == ("h264", "aac")
    expected = (1280, 720, 150) if stability else (640, 360, 75)
    assert (video["width"], video["height"], int(video["nb_read_frames"])) == expected, video
    assert int(audio["nb_read_frames"]) > 0
    assert (int(audio["sample_rate"]), audio["channels"]) == ((48000, 2) if stability else (44100, 1))
    if stability:
        # Measure the received H.264 payload rather than trusting encoder metadata.
        packets = [p for p in info["packets"] if p["stream_index"] == video["index"]]
        kbps = sum(int(p["size"]) for p in packets) * 8 / 5000
        assert 2550 <= kbps <= 3450, kbps
        keyframes = [i for i, p in enumerate(packets) if "K" in p["flags"]]
        assert keyframes == [0, 60, 120], keyframes


with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
    embedded = "--embedded" in sys.argv
    full = "--worker" in sys.argv
    stability = "--stability" in sys.argv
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
    command = [str(program), "check", endpoint, "--yes", "--input", str(clip),
               "--max-log-bytes", "64", "--json", "-"]
    if stability:
        command += ["--stream-key", "nested/original?sign=A%2BB+C", "--test-stream", "room",
                    "--stability", "--width", "1280", "--height", "720", "--fps", "30",
                    "--bitrate-kbps", "3000", "--push-duration", "5"]
    else:
        command += ["--stream-key", "nested/room?sign=A%2BB+C", "--allow-push-original"]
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
                    # This server waits for C2 before it sends S2.
                    s1 = bytes(8) + os.urandom(1528)
                    conn.sendall(bytes([3]) + s1)
                    c2 = read_exact(conn, 1536)
                    assert c2[8:] == s1[8:]
                    conn.sendall(c[1:])
                    capture = relay_publish(listener, receiver_address)
                    report = json.loads(cli.communicate(timeout=25)[0])
                    assert report["stream_name"] == "***"
                    assert all(s not in str(report) for s in ["room", "nested/", "token=ABC", "sign=A"])
                    assert report["checks"][3]["status"] == "PASS", report
                    detail = next(e for e in report["evidence"] if e["type"]=="ffmpeg")
                    assert detail["complete"] and detail["frames"] == (150 if stability else 75), detail
                    assert detail["source"] == ("testsrc2" if stability else "test-card")
                    assert abs(detail["elapsed_ms"] - (5000 if stability else 3000)) <= 100
                    transport = next(e for e in report["evidence"] if e["type"] == "publish")
                    assert transport["bitrate_kbps"] > 0, transport
                    assert transport["complete"] and transport["frames"] == detail["frames"], transport
                    if stability:
                        assert detail["bitrate_kbps"] == 3000 and detail["fps"] == 30, detail
                    assert [e["protocol"] for e in report["evidence"] if e["type"]=="route"] == ["icmp","tcp","udp"]
                    verify_publish(capture, endpoint, full)
                    assert report["overall"] == "PASS_WITH_WARNINGS", report
                    assert "MEDIA_NO_AUDIO" in report["warning_codes"]
                    assert cli.returncode == 0
                    receiver.wait(5)
                    assert (Path(tmp)/"out.flv").stat().st_size > 1024
                    verify_media(ffprobe, Path(tmp) / "out.flv", stability)
                    subprocess.run([ffmpeg, "-v", "error", "-xerror", "-i", str(Path(tmp)/"out.flv"), "-f", "null", "-"], check=True)
                    if embedded:
                        assert not list(scratch.glob("rtmp-check-*")), "temporary tools left behind"
                    case = "720p CBR" if stability else "worker" if full else "split URL"
                    print(f"Loopback publish and media check passed ({case})")
                finally:
                    receiver.kill()

# Also cover the desktop worker and an independent stream at a realistic bitrate.
if not full and not stability:
    subprocess.run([sys.executable, __file__, *sys.argv[1:], "--worker"], check=True)
    subprocess.run([sys.executable, __file__, *sys.argv[1:], "--stability"], check=True)
