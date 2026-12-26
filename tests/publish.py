"""Exercise RTMP negotiation, refusal and recovery using loopback only."""
import json
import os
import socket
import struct
import subprocess
from contextlib import contextmanager
from pathlib import Path

PROGRAM = Path("target/debug/rtmp-check")
HOST = "127.0.0.1"


def exact(peer, n):
    data = bytearray()
    while len(data) < n:
        part = peer.recv(n - len(data))
        assert part, "client closed prematurely"
        data.extend(part)
    return bytes(data)


def handshake(peer, valid=True):
    peer.settimeout(10)
    c = exact(peer, 1537)
    assert c[0] == 3
    s1 = bytes(8) + os.urandom(1528)
    peer.sendall(b"\x03" + s1)
    assert exact(peer, 1536)[8:] == s1[8:]
    peer.sendall(c[1:] if valid else bytes(1536))


def message(peer):
    header = exact(peer, 12)
    assert header[0] < 64
    remaining = int.from_bytes(header[4:7], "big")
    data = bytearray()
    while remaining:
        size = min(remaining, 4096)
        data.extend(exact(peer, size))
        remaining -= size
        if remaining:
            assert exact(peer, 1)[0] == 192 | header[0]
    return header[7], data


def string(value):
    data = value.encode()
    return b"\x02" + struct.pack(">H", len(data)) + data


def number(value):
    return b"\x00" + struct.pack(">d", value)


def reply(peer, name, tx, obj, stream=0):
    body = string(name) + number(tx) + b"\x05" + obj
    peer.sendall(b"\x03\0\0\0" + len(body).to_bytes(3, "big") + b"\x14" +
                 struct.pack("<I", stream) +
                 b"\xc3".join(body[i:i+128] for i in range(0, len(body), 128)))


def status(code, description, level="error"):
    fields = {"level": level, "code": code, "description": description}
    return b"\x03" + b"".join(string(k)[1:] + string(v) for k, v in fields.items()) + b"\0\0\x09"


def connect(peer):
    handshake(peer)
    assert message(peer) == (1, struct.pack(">I", 4096))
    kind, body = message(peer)
    assert kind == 20 and body.startswith(string("connect"))
    assert b"demo-password" not in body
    return body


def start(peer, refuse=False):
    connect(peer)
    reply(peer, "_result", 1, status("NetConnection.Connect.Success", "ok", "status"))
    for name in ("releaseStream", "FCPublish", "createStream"):
        assert message(peer)[1].startswith(string(name))
    reply(peer, "_result", 4, number(1))
    assert message(peer)[1].startswith(string("publish"))
    result = status("NetStream.Publish.BadName", "Invalid stream name. PRIVATE") if refuse else \
        status("NetStream.Publish.Start", "ok", "status")
    reply(peer, "onStatus", 0, result, 1)


@contextmanager
def check(framed=False, push_timeout=None, **options):
    with socket.socket() as listener:
        listener.bind((HOST, 0))
        listener.listen()
        listener.settimeout(10)
        base = f"rtmp://{HOST}:{listener.getsockname()[1]}/live"
        request = dict(url=base, stream_key="PRIVATE", confirmed=True, original=True,
                       network={"trace": ""}, bind_ip=HOST, ip_family="ipv4")
        request.update(options)
        if request.get("test"):
            request["test"] = base + "/" + request["test"]
        args = [PROGRAM, "--diagnostic-worker"]
        if push_timeout:
            args = [PROGRAM, "check", base + "/PRIVATE", "--allow-push-original", "--yes",
                    "--trace", "off", "--push-timeout", str(push_timeout), "--json", "-"]
        if framed:
            args += ["--log-initialized", "--framed"]
        with subprocess.Popen(args, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as child:
            data = json.dumps(request).encode()
            if framed:
                child.stdin.write(struct.pack(">I", len(data)) + data)
                child.stdin.flush()
            else:
                child.stdin.write(data)
                child.stdin.close()
                child.stdin = None
            try:
                yield listener, child
            finally:
                if child.poll() is None:
                    child.kill()


def report(child, expected=0):
    data = child.communicate(timeout=10)[0]
    assert child.returncode == expected
    for secret in [b"PRIVATE", b"demo-password", b"demo-user", b"challenge="]:
        assert secret not in data
    return json.loads(data)


for original, test in [("room", "room.flv"), ("a%2Bb", "a+b")]:
    with check(original=False, stream_key=original, test=test) as (listener, child):
        assert report(child)["failure_code"] == "URL_INVALID"
        listener.setblocking(False)
        try:
            listener.accept()
            raise AssertionError("an aliased original stream reached the network")
        except BlockingIOError:
            pass

with check() as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer, valid=False)
    assert report(child)["failure_code"] == "RTMP_HANDSHAKE_FAILED"

with check(input="missing-test-media.mp4", confirmed=False, original=False) as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    result = report(child)
    assert result["failed_stage"] == "E" and result["checks"][3]["status"] == "SKIP"

with check() as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    with listener.accept()[0] as peer:
        start(peer, refuse=True)
        assert peer.recv(1) == b""
    result = report(child)
    assert result["failure_code"] == "PUBLISH_BAD_NAME" and result["overall"] == "FAIL", result

with check(username="demo-user", password="demo-password") as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    for step, reason in enumerate(["[ code=403 need auth; authmod=adobe ]",
                                  "[ authmod=adobe ] : ?reason=needauth&user=demo-user&salt=s+==&challenge=c",
                                  "[ authmod=adobe ] : ?reason=authfailed"]):
        with listener.accept()[0] as peer:
            data = connect(peer)
            assert (b"user=demo-user" in data) == (step > 0)
            assert (b"&response=" in data) == (step == 2)
            reply(peer, "_error", 1, status("NetConnection.Connect.Rejected", reason))
    assert report(child)["failure_code"] == "AUTH_FAILED"

# A rejection after Publish.Start still fails the check, even when the last
# frame was written. An interrupted stream retains partial transport metrics.
for late in (False, True):
    with check() as (listener, child):
        listener.accept()[0].close()
        with listener.accept()[0] as peer:
            handshake(peer)
        with listener.accept()[0] as peer:
            start(peer)
            frames = 0
            while frames < (75 if late else 3):
                kind, data = message(peer)
                frames += int(kind == 9 and data[1] == 1)
            if late:
                reply(peer, "onStatus", 0, status("NetStream.Publish.Denied", "PRIVATE"), 1)
                while peer.recv(65536):
                    pass
        result = report(child)
        assert result["failure_code"] == ("SERVER_REJECTED" if late else "PUBLISH_INTERRUPTED"), result
        event = next(e for e in result["evidence"] if e["type"] == "publish")
        assert not event["complete"] and event["frames"] >= frames and event["bytes"] > 0, event

with check(push_timeout=2) as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    with listener.accept()[0] as peer:
        start(peer)
        while peer.recv(65536):
            pass
    result = report(child, expected=1)
    assert result["failure_code"] == "PUSH_TIMEOUT", result
    event = next(e for e in result["evidence"] if e["type"] == "publish")
    assert not event["complete"] and 0 < event["frames"] < 75, event


with check(original=False, test="backup", stability=True, push_duration=5,
           bitrate_kbps=1000, reconnect=True) as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    with listener.accept()[0] as peer:
        start(peer)
        while True:
            kind, payload = message(peer)
            if kind == 9 and payload[1] == 1:
                break
    with listener.accept()[0] as peer:
        start(peer)
        headers = set()
        first = True
        while True:
            kind, payload = message(peer)
            if kind == 20 and payload.startswith(string("deleteStream")):
                break
            if kind in (8, 9) and payload[1] == 0:
                headers.add(kind)
            if kind == 9 and payload[1] == 1 and first:
                assert payload[0] >> 4 == 1 and headers == {8, 9}
                first = False
        assert not first
    result = report(child)
    event = next(e for e in result["evidence"] if e["type"] == "publish")
    assert event["reconnects"] == 1 and event["dropped_frames"] > 0, event
    assert event["frames"] + event["dropped_frames"] == 150, event
    assert "PUBLISH_UNSTABLE" in result["warning_codes"]
    assert result["checks"][3]["status"] == "WARN" and event["complete"]
    assert str(event["frames"]) + " / 150" in result["checks"][3]["detail"]
    assert result["overall"] == "PASS_WITH_WARNINGS"
# Simulate window close by dropping the parent end of the control pipe.
with check(framed=True) as (listener, child):
    listener.accept()[0].close()
    with listener.accept()[0] as peer:
        handshake(peer)
    with listener.accept()[0] as peer:
        start(peer)
        while True:
            kind, data = message(peer)
            if kind == 9 and data[1] == 1:
                break
        # Where Linux exposes child PIDs, check the actual encoder command
        # and ensure it is reaped before the worker exits.
        proc = Path("/proc", str(child.pid), "task")
        children = [int(pid) for path in proc.glob("*/children")
                    for pid in path.read_text().split()]
        if children:
            assert len(children) == 1
            args = Path("/proc", str(children[0]), "cmdline").read_bytes()
            assert b"pipe:1" in args and b"PRIVATE" not in args and b"rtmp://" not in args
        child.stdin.close()
        assert child.wait(timeout=2) == 2
        assert not any(Path("/proc", str(pid)).exists() for pid in children)
        while peer.recv(65536):
            pass

print("Publish protection, handshake, errors, authentication, partial stats, reconnect and cancellation passed")
