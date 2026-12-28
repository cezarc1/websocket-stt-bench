"""A raw WebSocket client that can also send what a well-behaved one can't."""

import base64
import json
import os
import socket
import struct
import time

TEXT, BINARY, CLOSE, PING, PONG = 1, 2, 8, 9, 10
START = b'{"type":"start"}'


def frame(opcode, payload, last=True):
    size = len(payload)
    head = bytes([opcode | (0x80 if last else 0)])
    if size < 126:
        head += bytes([0x80 | size])
    elif size < 65536:
        head += struct.pack("!BH", 0xFE, size)
    else:
        head += struct.pack("!BQ", 0xFF, size)
    key = os.urandom(4)
    mask = (key * (size // 4 + 1))[:size]
    masked = (int.from_bytes(payload, "big") ^ int.from_bytes(mask, "big")).to_bytes(size, "big")
    return head + key + masked


class Client:
    def __init__(self, address, start=True, timeout=5.0, receive_buffer=None):
        self.socket = socket.socket()
        if receive_buffer:
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, receive_buffer)
        self.socket.settimeout(timeout)
        self.socket.connect(address)
        self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.buffer = b""
        key = base64.b64encode(os.urandom(16)).decode()
        request = (
            "GET /ws/stt HTTP/1.1\r\nHost: gateway\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n"
        ).encode()
        self.socket.sendall(request)
        while b"\r\n\r\n" not in self.buffer:
            self.fill()
        head, self.buffer = self.buffer.split(b"\r\n\r\n", 1)
        assert head.startswith(b"HTTP/1.1 101 "), head
        if start:
            self.send(TEXT, START)

    def fill(self):
        data = self.socket.recv(65536)
        if not data:
            raise EOFError
        self.buffer += data

    def send(self, opcode, payload=b"", last=True):
        self.socket.sendall(frame(opcode, payload, last))

    def take(self, count):
        while len(self.buffer) < count:
            self.fill()
        data, self.buffer = self.buffer[:count], self.buffer[count:]
        return data

    def receive(self, timeout=5.0):
        self.socket.settimeout(timeout)
        first, size = self.take(2)
        assert first & 0x70 == 0 and first & 0x80 and size < 127, (first, size)
        if size == 126:
            size = struct.unpack("!H", self.take(2))[0]
        return first & 15, self.take(size)

    def message(self, timeout=5.0):
        opcode, payload = self.receive(timeout)
        assert opcode == TEXT, (opcode, payload)
        return json.loads(payload)

    def close_code(self, timeout=1.0):
        opcode, payload = self.receive(timeout)
        assert opcode == CLOSE, (opcode, payload)
        return struct.unpack("!H", payload[:2])[0] if payload else None

    def is_quiet(self, seconds):
        self.socket.settimeout(seconds)
        try:
            self.receive(seconds)
        except TimeoutError:
            return True
        return False

    def drop(self):
        self.socket.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.drop()


def health(address):
    with socket.create_connection(address, 3) as plain:
        plain.sendall(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        data = b""
        while part := plain.recv(4096):
            data += part
    return data


def wait_for(address, seconds=15):
    end = time.monotonic() + seconds
    while True:
        try:
            # Docker's port proxy may accept before the gateway listens, and then close.
            if health(address).startswith(b"HTTP/1.1 200 "):
                return
        except OSError:
            pass
        if time.monotonic() > end:
            raise TimeoutError(f"{address} isn't healthy")
        time.sleep(0.1)
