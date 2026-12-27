"""A private tracker and one or eight local BitTorrent seeds for link-lab.sh."""
import asyncio
import hashlib
import os
import socket
from pathlib import Path
import struct
import sys
import time

home = Path(sys.argv[1])
piece_size = 256 * 1024
size = 32 * 1024 * 1024
payload = hashlib.shake_256(b"Minnow link test").digest(size)


def encode(value):
    if isinstance(value, bytes):
        return str(len(value)).encode() + b":" + value
    if isinstance(value, int):
        return b"i%d" % value + b"e"
    return b"d" + b"".join(encode(k) + encode(value[k]) for k in sorted(value)) + b"e"


info = {
    b"name": b"Minnow lab.bin",
    b"length": size,
    b"piece length": piece_size,
    b"pieces": b"".join(hashlib.sha1(payload[i:i + piece_size]).digest()
                       for i in range(0, size, piece_size)),
    b"private": 1,
}
identity = hashlib.sha1(encode(info)).digest()
mode = os.environ.get("MINNOW_LAB", "")
seeds = range(2, 3 if mode.startswith("--mptcp") else 10)
peers = b"".join(bytes([198, 18, 0, i]) + struct.pack("!H", 6881) for i in seeds)


async def tracker(reader, writer):
    await reader.readuntil(b"\r\n\r\n")
    if not (home / "start").exists():
        (home / "start").write_text(str(time.monotonic()))
    body = encode({b"interval": 5, b"peers": peers, b"complete": len(seeds)})
    writer.write(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n" % len(body) + body)
    await writer.drain()
    writer.close()


async def seed(reader, writer):
    with (home / "accepted").open("a") as log:
        print(writer.get_extra_info("peername"), file=log)

    def send(msg):
        writer.write(struct.pack("!I", len(msg)) + msg)

    try:
        handshake = await reader.readexactly(68)
        if handshake[28:48] != identity:
            return
        address = writer.get_extra_info("sockname")[0]
        writer.write(handshake[:20] + bytes(8) + identity + hashlib.sha1(address.encode()).digest())
        send(b"\x05" + b"\xff" * (size // piece_size // 8))
        send(b"\x01")
        while True:
            length, = struct.unpack("!I", await reader.readexactly(4))
            if length > 65536:
                return
            msg = await reader.readexactly(length)
            if len(msg) == 13 and msg[0] == 6:
                index, offset, count = struct.unpack("!III", msg[1:])
                start = index * piece_size + offset
                if count > 16384 or start + count > size:
                    return
                send(b"\x07" + msg[1:9] + payload[start:start + count])
                await writer.drain()
    except (asyncio.IncompleteReadError, ConnectionError):
        pass
    finally:
        writer.close()


async def main():
    servers = [await asyncio.start_server(tracker, "198.18.0.1", 8888)]
    for i in seeds:
        protocol = 262 if mode.startswith("--mptcp") and mode != "--mptcp-tcp" else socket.IPPROTO_TCP
        listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM, protocol)
        listener.bind((f"198.18.0.{i}", 6881))
        servers.append(await asyncio.start_server(seed, sock=listener))
    (home / "expected").write_text(hashlib.sha256(payload).hexdigest())
    (home / "lab.torrent").write_bytes(encode({b"announce": b"http://198.18.0.1:8888/announce", b"info": info}))
    await asyncio.gather(*(s.serve_forever() for s in servers))


asyncio.run(main())
