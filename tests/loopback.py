"""Exercise the production CLI with a local FFmpeg RTMP listener only."""
import json
import socket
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


with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
    clip = Path(tmp) / "clip.mp4"
    subprocess.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                    "testsrc2=size=160x90:rate=15", "-c:v", "libx264",
                    "-t", "1", str(clip)], check=True)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    listener.settimeout(5)
    url = f"rtmp://127.0.0.1:{listener.getsockname()[1]}/live/test"
    with subprocess.Popen(["target/debug/rtmp-check", "check", url.rsplit("/",1)[0], "--stream-key", "test", "--yes",
                           "--allow-push-original", "--input", str(clip),
                           "--json", "-"], stdout=subprocess.PIPE) as cli:
        listener.accept()[0].close()
        with listener.accept()[0] as conn:
            conn.settimeout(5)
            c = read_exact(conn, 1537)
            listener.close()
            with subprocess.Popen(["ffmpeg", "-v", "error", "-listen", "1",
                                   "-i", url, "-c", "copy", "-y", str(Path(tmp)/"out.flv")]) as receiver:
                try:
                    import time
                    time.sleep(0.5)
                    conn.sendall(bytes([3]) + bytes(1536) + c[1:])
                    read_exact(conn, 1536)
                    report = json.loads(cli.communicate(timeout=25)[0])
                    assert report["stream_name"] == "***"
                    assert "/live/test" not in str(report)
                    assert report["overall"] == "PASS_WITH_WARNINGS", report
                    assert "MEDIA_NO_AUDIO" in report["warning_codes"]
                    assert cli.returncode == 0
                    receiver.wait(5)
                    assert (Path(tmp)/"out.flv").stat().st_size > 1024
                    info = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(Path(tmp)/"out.flv")]))
                    assert {"h264","aac"} <= {s["codec_name"] for s in info["streams"]}
                    subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", str(Path(tmp)/"out.flv"), "-f", "null", "-"], check=True)
                    print("Loopback publish and media check passed")
                finally:
                    receiver.kill()
