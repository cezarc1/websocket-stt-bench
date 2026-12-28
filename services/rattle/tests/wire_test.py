"""Tests a running gateway over real sockets. `run.sh` starts what they need.

FAST is a gateway on a simulator that answers in 75 ms, and SLOW is one on a simulator that takes 1200 ms, longer than
the time between flushes. BROKEN is a gateway whose inference server is this script, and it misbehaves. SPREAD is like
FAST, but gives each session a random phase, as in the benchmark.
"""

import select
import socket
import struct
import subprocess
import sys
import threading
import time
import traceback
import urllib.request
from concurrent.futures import ThreadPoolExecutor

from wsclient import BINARY, CLOSE, PING, PONG, START, TEXT, Client, frame, health, wait_for

HOST = "127.0.0.1"
FAST, SLOW, BROKEN, SPREAD = (HOST, 9500), (HOST, 9510), (HOST, 9520), (HOST, 9530)
SLOW_ADMIN = "http://127.0.0.1:9611"
BROKEN_UPSTREAM = 9620
PASSES = {FAST: 4, SLOW: 3, SPREAD: 4}
DELAY = {FAST: 75, SLOW: 1200, SPREAD: 75}
ABANDONED = 2
FRAME = 640

PARTIAL_KEYS = {
    "type", "oldest_frame_seq", "newest_frame_seq", "frames", "rms", "zero_crossings", "checksum", "samples",
    "transcript", "audio_bytes", "cpu_passes", "model_delay_ms", "flush_lateness_ms", "inflight_model_jobs",
}  # fmt: skip


def pcm(seed):
    return struct.pack("<320h", *(((i * 7919 + seed * 104729) % 65536) - 32768 for i in range(320)))


def stub(audio, passes):
    """The checksum and crossings that the simulator has to find, written from its description."""
    samples = [value for (value,) in struct.iter_unpack("<h", audio)]
    checksum, crossings, previous, count = 2166136261, 0, 0, 0
    for index in range(passes):
        for sample in samples:
            crossings += count > 0 and (sample < 0) != (previous < 0)
            checksum = ((checksum ^ ((sample + 32768 + index) & 0xFFFF)) * 16777619) & 0xFFFFFFFF
            previous, count = sample, count + 1
    return checksum, crossings, count


def check_partial(partial, sent, address):
    """`sent` are all frames of the session."""
    assert set(partial) == PARTIAL_KEYS, partial
    oldest, newest = partial["oldest_frame_seq"], partial["newest_frame_seq"]
    audio = b"".join(sent[oldest - 1 : newest])
    assert partial["frames"] == newest - oldest + 1 and partial["audio_bytes"] == len(audio), partial
    found = partial["checksum"], partial["zero_crossings"], partial["samples"]
    assert found == stub(audio, PASSES[address]), partial
    assert (partial["cpu_passes"], partial["model_delay_ms"]) == (PASSES[address], DELAY[address]), partial
    assert partial["inflight_model_jobs"] == 0 and 0 <= partial["flush_lateness_ms"] < 500, partial


def ledger():
    """The slow simulator's own record of its requests."""
    data = urllib.request.urlopen(SLOW_ADMIN + "/admin/ledger", timeout=5).read()
    return [struct.unpack_from("<Q5IQIIHB", data, at) for at in range(40, len(data), 48)]


def stream(client, seed, seconds):
    """Sends a frame every 20 ms, and gives all frames and messages, with the time of each message."""
    sent, received = [], []
    begun = time.monotonic()
    while (now := time.monotonic()) < begun + seconds:
        while len(sent) * 0.02 <= now - begun:
            sent.append(pcm(seed + len(sent)))
            client.send(BINARY, sent[-1])
        if client.buffer or select.select([client.socket], [], [], 0.005)[0]:
            received.append((time.monotonic(), client.message()))
    return sent, received


def check_order(partials):
    """Every frame is in exactly one batch."""
    oldest = [partial["oldest_frame_seq"] for partial in partials]
    newest = [partial["newest_frame_seq"] for partial in partials]
    assert oldest == [1] + [last + 1 for last in newest[:-1]], (oldest, newest)


def test_health_on_the_same_port():
    assert health(FAST).startswith(b"HTTP/1.1 200 ")
    with socket.create_connection(FAST, 3) as plain:
        plain.sendall(b"GET /ws/stt HTTP/1.1\r\nHost: x\r\n\r\n")
        assert plain.recv(4096).startswith(b"HTTP/1.1 400 ")


def test_one_frame_then_silence():
    with Client(FAST) as client:
        sent = [pcm(1)]
        client.send(BINARY, sent[0])
        check_partial(client.message(), sent, FAST)
        assert client.is_quiet(1.5)
        sent.append(pcm(2))
        client.send(BINARY, sent[1])
        partial = client.message()
        check_partial(partial, sent, FAST)
        assert partial["oldest_frame_seq"] == 2


def test_cadence():
    """The flushes keep their grid for a session that streams and for one that sends one frame at a time."""
    with Client(FAST) as client:
        sent, received = stream(client, 100, 5.5)
    partials = [partial for _, partial in received]
    for partial in partials:
        check_partial(partial, sent, FAST)
    check_order(partials)
    assert len(partials) == 5 and all(40 <= partial["frames"] <= 60 for partial in partials), partials
    streaming = [arrival for arrival, _ in received]
    with Client(FAST) as client:
        single, sent = [], []
        for second in range(4):
            sent.append(pcm(second))
            client.send(BINARY, sent[-1])
            check_partial(client.message(), sent, FAST)
            single.append(time.monotonic())
    for arrived in (streaming, single):
        # A timer that starts anew with each reply is 75 ms later every time.
        drift = [arrival - arrived[0] - second for second, arrival in enumerate(arrived)]
        assert all(abs(late) < 0.2 for late in drift), drift


def test_phases_are_spread():
    def first(seed):
        with Client(SPREAD) as client:
            begun = time.monotonic()
            client.send(BINARY, pcm(seed))
            check_partial(client.message(), [pcm(seed)], SPREAD)
            return time.monotonic() - begun

    with ThreadPoolExecutor(40) as pool:
        waits = sorted(pool.map(first, range(40)))
    assert waits[0] < 1.4 and waits[-1] > 1.7 and 1.0 <= waits[0] and waits[-1] < 2.6, waits


def test_bytes_that_trickle():
    data = frame(TEXT, START) + frame(BINARY, pcm(3))
    with Client(FAST, start=False) as client:
        for at in range(0, len(data), 7):
            client.socket.sendall(data[at : at + 7])
            time.sleep(0.002)
        check_partial(client.message(), [pcm(3)], FAST)


def test_fragments_and_pings():
    payload = pcm(4)
    with Client(FAST, start=False) as client:
        client.send(TEXT, START[:5], last=False)
        client.send(PING, b"mid")
        client.send(0, START[5:])
        assert client.receive() == (PONG, b"mid")
        client.send(BINARY, payload[:100], last=False)
        client.send(0, b"", last=False)
        client.send(PING, b"x" * 125)
        client.send(0, payload[100:])
        assert client.receive() == (PONG, b"x" * 125)
        check_partial(client.message(), [payload], FAST)


def closes(address, opcode, payload, code, start=True):
    with Client(address, start=start) as client:
        client.send(opcode, payload)
        got = client.close_code()
        assert got == code, (len(payload), got, code)
        try:
            client.send(CLOSE, struct.pack("!H", code))
            client.receive(1)
        except (EOFError, ConnectionError):
            return
        raise AssertionError("the connection stayed open")


def test_bad_starts():
    for text in [b"", b"{}", b"start", b'{"type":"stop"}', b'{"type":"start","x":1}', b'{"type":"start"', b"\xff\xfe"]:
        closes(FAST, TEXT, text, 1002, start=False)
    closes(FAST, BINARY, pcm(0), 1002, start=False)
    closes(FAST, TEXT, START, 1002)


def test_bad_sizes():
    for size in [0, 10, 639, 641, 1280, 4096, 4097, 8193, 65535, 65536]:
        closes(FAST, BINARY, bytes(size), 1003)
    closes(FAST, BINARY, bytes(65537), 1009)


def test_close_is_prompt_while_inference_runs():
    with Client(SLOW) as client:
        client.send(BINARY, pcm(5))
        time.sleep(1.3)
        begun = time.monotonic()
        client.send(CLOSE, struct.pack("!H", 1000))
        assert client.close_code() == 1000
        try:
            client.receive(1)
        except EOFError:
            pass
        assert time.monotonic() - begun < 0.6


def test_slow_inference_never_overlaps():
    """Two sessions speak at once, and the simulator's ledger tells when each request began and ended."""

    def speak(seed):
        with Client(SLOW) as client:
            sent, received = stream(client, seed, 8)
        partials = [partial for _, partial in received]
        for partial in partials:
            check_partial(partial, sent, SLOW)
        check_order(partials)
        # A tick was skipped, so a batch holds about two seconds.
        assert len(partials) >= 3 and 80 <= partials[1]["frames"] <= 120, partials
        return {partial["checksum"] for partial in partials}

    with ThreadPoolExecutor() as pool:
        sessions = list(pool.map(speak, [1000, 5000]))
    rows = ledger()
    spans = [sorted((row[0], row[0] + row[4]) for row in rows if row[7] in checksums) for checksums in sessions]
    for one, checksums in zip(spans, sessions):
        assert len(one) == len(checksums), (one, checksums)
        assert all(end <= begin for (_, end), (begin, _) in zip(one, one[1:])), one
        assert all(end - begin > 1_100_000 for begin, end in one), one
    # Both had a request at the same time, so they don't wait for each other.
    assert any(a < d and c < b for a, b in spans[0] for c, d in spans[1]), spans


def test_a_burst_fills_the_buffer():
    """2,500 frames come at once. The gateway may hold 1,000, and has to take the rest later without a loss."""
    sent = [pcm(20_000 + index) for index in range(2500)]
    with Client(SLOW, timeout=20) as client:
        writer = threading.Thread(target=lambda: client.socket.sendall(b"".join(frame(BINARY, one) for one in sent)))
        writer.start()
        partials = []
        while not partials or partials[-1]["newest_frame_seq"] < len(sent):
            partials.append(client.message(20))
        writer.join()
    for partial in partials:
        check_partial(partial, sent, SLOW)
    check_order(partials)
    assert max(partial["frames"] for partial in partials) == 1000, partials


def test_a_flood_is_held_back():
    """A client sends as fast as it can. The gateway may take 1,000 frames per flush, and the sockets hold a few MiB."""
    frames = frame(BINARY, pcm(0)) * 100
    with Client(SLOW) as client:
        client.socket.setblocking(False)
        accepted, end = 0, time.monotonic() + 4
        while (left := end - time.monotonic()) > 0:
            if select.select([], [client.socket], [], left)[1]:
                accepted += client.socket.send(frames[accepted % len(frames) :])
    assert accepted < 16 * 2**20, f"it took {accepted / 2**20:.0f} MiB"


def test_disconnect_during_inference():
    """The dropped sessions' requests are canceled, and the session that remains gets its own answers."""
    dropped = [Client(SLOW) for _ in range(20)]
    checksums = {stub(pcm(9000 + index), PASSES[SLOW])[0] for index in range(20)}
    with Client(SLOW) as client:
        for index, other in enumerate(dropped):
            other.send(BINARY, pcm(9000 + index))
        client.send(BINARY, pcm(6))
        time.sleep(1.5)
        for other in dropped:
            other.drop()
        check_partial(client.message(), [pcm(6)], SLOW)
        client.send(BINARY, pcm(7))
        check_partial(client.message(), [pcm(6), pcm(7)], SLOW)
    statuses = [row[10] for row in ledger() if row[7] in checksums]
    assert statuses == [ABANDONED] * 20, statuses


def test_many_sessions_at_once():
    def speak(seed):
        with Client(FAST, timeout=15) as client:
            sent = []
            for _ in range(2):
                sent.append(pcm(seed * 10 + len(sent)))
                client.send(BINARY, sent[-1])
                check_partial(client.message(15), sent, FAST)

    with ThreadPoolExecutor(250) as pool:
        list(pool.map(speak, range(250)))


def test_a_peer_that_never_reads():
    """It is dropped. Docker's port proxy hides that from here, so the gateway's own list of sockets tells."""

    def open_sockets():
        command = ["docker", "exec", f"rattle-test-{FAST[1]}", "cat", "/proc/net/tcp"]
        rows = [line.split() for line in subprocess.check_output(command, text=True).splitlines()[1:]]
        # Neither listening nor waiting for late packets.
        return sum(row[1].endswith(f":{9500:04X}") and row[3] not in ("0A", "06") for row in rows)

    def wait_for_sockets(count, seconds):
        end = time.monotonic() + seconds
        while (now := open_sockets()) != count:
            assert time.monotonic() < end, f"{now} sockets are open, not {count}"
            time.sleep(0.2)

    # Nothing is left of the sessions of the tests before.
    wait_for_sockets(0, 3)
    client = Client(FAST, receive_buffer=2048)
    client.socket.settimeout(1)
    try:
        client.socket.sendall(frame(PING, b"p" * 125) * 100_000)
    except TimeoutError:
        pass
    assert open_sockets() == 1
    wait_for_sockets(0, 8)
    client.drop()


def h2_frame(kind, flags, stream, payload=b""):
    return len(payload).to_bytes(3, "big") + bytes([kind, flags]) + stream.to_bytes(4, "big") + payload


class BrokenUpstream:
    """An HTTP/2 server that does with each request what `mode` says: shut, 500, 429 or silent."""

    def __init__(self):
        self.prefaces = []
        self.connections = 0
        self.mode = "shut"
        self.server = socket.create_server(("", BROKEN_UPSTREAM))
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            peer, _ = self.server.accept()
            self.connections += 1
            threading.Thread(target=self.answer, args=(peer,), daemon=True).start()

    def answer(self, peer):
        def take(count):
            data = b""
            while len(data) < count:
                part = peer.recv(count - len(data))
                if not part:
                    raise EOFError
                data += part
            return data

        with peer:
            try:
                self.prefaces.append(take(24))
                if self.mode == "shut":
                    return
                peer.sendall(h2_frame(4, 0, 0))
                while True:
                    head = take(9)
                    take(int.from_bytes(head[:3], "big"))
                    kind, flags, stream = head[3], head[4], int.from_bytes(head[5:], "big")
                    if kind == 4 and not flags & 1:
                        peer.sendall(h2_frame(4, 1, 0))
                    # The end of a request. `:status` is a name in HPACK's table, and 500 is there with its value.
                    if kind == 0 and flags & 1 and self.mode != "silent":
                        status = {"500": b"\x8e", "429": b"\x08\x03429"}[self.mode]
                        peer.sendall(h2_frame(1, 4, stream, status) + h2_frame(0, 1, stream, b"broken"))
            except (EOFError, OSError):
                pass


def test_broken_upstream():
    upstream = BrokenUpstream()

    def error(sequence):
        client.send(BINARY, pcm(sequence))
        message = client.message()
        assert message["type"] == "error" and message["stage"] == "inference_request", message
        found = message["oldest_frame_seq"], message["newest_frame_seq"], message["audio_bytes"]
        assert found == (sequence, sequence, FRAME) and message["retryable"], message
        return message["kind"], message["inference_status"], message["inference_elapsed_ms"]

    with Client(BROKEN) as client:
        assert error(1)[:2] == ("connection_reset", None)
        upstream.mode = "500"
        assert error(2)[:2] == ("http_5xx", 500)
        upstream.mode = "429"
        assert error(3)[:2] == ("http_429", 429)
        assert upstream.connections == 2, "an answer with an error isn't a reason to connect again"
        upstream.mode = "silent"
        kind, status, elapsed = error(4)
        assert (kind, status) == ("timeout", None) and 1900 < elapsed < 2600, elapsed
        upstream.mode = "500"
        assert error(5)[0] == "http_5xx"
        assert upstream.connections == 3, "a connection that gave no answer has to be replaced"
        client.send(PING, b"alive")
        assert client.receive() == (PONG, b"alive")
    assert set(upstream.prefaces) == {b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"}, upstream.prefaces


def main():
    for address in (FAST, SLOW, BROKEN, SPREAD):
        wait_for(address)
    names = sys.argv[1:] or [name for name in globals() if name.startswith("test_")]

    def run(name):
        begun = time.monotonic()
        try:
            globals()[name]()
        except BaseException:
            return f"FAILED  {name}\n{traceback.format_exc()}"
        return f"ok      {name} ({time.monotonic() - begun:.1f} s)"

    failures = 0
    # These are busy, or have tight limits on time.
    marks = "cadence", "phases", "close_is_prompt", "broken", "many", "never_reads", "flood"
    alone = [name for name in names if any(mark in name for mark in marks)]
    with ThreadPoolExecutor() as pool:
        results = list(pool.map(run, [name for name in names if name not in alone]))
    for result in results + [run(name) for name in alone]:
        failures += result.startswith("FAILED")
        print(result, flush=True)
    print(f"{len(names) - failures} passed, {failures} failed")
    sys.exit(failures > 0)


if __name__ == "__main__":
    main()
