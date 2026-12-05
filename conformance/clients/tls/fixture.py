"""Trusted loopback fixture for testing byte-preserving presentation Upgrade."""
import argparse
import base64
import hashlib
import pathlib
import socket


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--ready-file", type=pathlib.Path, required=True)
    args = parser.parse_args()
    with socket.create_server(("127.0.0.1", 0)) as listener:
        args.ready_file.write_text(str(listener.getsockname()[1]), encoding="ascii")
        with listener.accept()[0] as stream:
            stream.settimeout(5)
            with stream.makefile("rb") as source:
                request = source.readline(4096).decode("ascii").strip()
                assert request == "GET /presentation/ws?name=Fixture&uid=01020304&role=presenter&version=1.0 HTTP/1.1", request
                fields = {}
                for _ in range(64):
                    line = source.readline(4096).decode("ascii").strip()
                    if not line:
                        break
                    name, value = line.split(":", 1)
                    fields[name.lower()] = value.strip()
                assert fields["connection"].lower() == "upgrade"
                assert fields["upgrade"].lower() == "websocket"
                assert fields["authorization"] == "Basic " + base64.b64encode(b"fixture:disposable-token").decode()
                accept = base64.b64encode(hashlib.sha1(
                    (fields["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()
                ).digest())
                stream.sendall(b"HTTP/1.1 101 Switching Protocols\r\n"
                               b"Connection: Upgrade\r\nUpgrade: websocket\r\n"
                               b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n")
                close = source.read(6)
                assert close[:2] == b"\x88\x80", close


if __name__ == "__main__":
    main()
