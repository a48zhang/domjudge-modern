"""Check TLS trust, hostname and authenticated HTTP Upgrade independently of Java."""
import argparse
import base64
import hashlib
import json
import os
import secrets
import socket
import ssl


def remove_cert_ambiguity(addr, ca):
    # This client has no ambient public roots, only the disposable test CA.
    trusted = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    trusted.load_verify_locations(cafile=ca)
    with socket.create_connection(addr, timeout=5) as stream:
        with trusted.wrap_socket(stream, server_hostname="localhost") as tls:
            fingerprint = hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()
            security = {"hostname": "localhost", "tls": tls.version(), "certificate_sha256": fingerprint}

    # Positive trust alone is insufficient. Check that the same trust store
    # rejects a different hostname and that an empty trust store fails.
    empty = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    for context, hostname, label in (
        (trusted, "invalid.test", "wrong hostname"),
        (empty, "localhost", "unknown CA"),
    ):
        try:
            with socket.create_connection(addr, timeout=5) as stream:
                with context.wrap_socket(stream, server_hostname=hostname):
                    raise SystemExit(f"TLS unexpectedly accepted {label}")
        except ssl.SSLCertVerificationError:
            pass
    return trusted, security


def upgrade(ctx, addr, path):
    if not path.startswith("/") or any(c in path for c in "\r\n "):
        raise SystemExit("Invalid presentation path")
    key = base64.b64encode(secrets.token_bytes(16)).decode("ascii")
    expected = base64.b64encode(
        hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode("ascii")).digest()
    ).decode("ascii")
    headers = [
        f"GET {path} HTTP/1.1", f"Host: localhost:{addr[1]}",
        "Connection: Upgrade", "Upgrade: websocket",
        f"Sec-WebSocket-Key: {key}", "Sec-WebSocket-Version: 13",
    ]
    if "DJ_REMOTE_WS_PASSWORD" in os.environ:
        user = os.environ.get("DJ_REMOTE_WS_USER", "resolver")
        auth = base64.b64encode(f"{user}:{os.environ['DJ_REMOTE_WS_PASSWORD']}".encode()).decode("ascii")
        headers.append(f"Authorization: Basic {auth}")
    with socket.create_connection(addr, timeout=5) as stream:
        with ctx.wrap_socket(stream, server_hostname="localhost") as tls:
            tls.sendall(("\r\n".join(headers) + "\r\n\r\n").encode("ascii"))
            with tls.makefile("rb") as source:
                status = source.readline(4096).decode("ascii").strip()
                result = {}
                for _ in range(64):
                    field = source.readline(4096).decode("ascii").strip()
                    if not field:
                        break
                    name, value = field.split(":", 1)
                    result[name.strip().lower()] = value.strip()
                if status.split()[1:2] != ["101"]:
                    raise SystemExit(f"Expected HTTP 101, got {status!r}")
                if result.get("upgrade", "").lower() != "websocket":
                    raise SystemExit("Missing WebSocket Upgrade response")
                if "upgrade" not in {x.strip().lower() for x in result.get("connection", "").split(",")}:
                    raise SystemExit("Missing Connection Upgrade response")
                if result.get("sec-websocket-accept") != expected:
                    raise SystemExit("Incorrect WebSocket accept digest")

                # Close with a correctly masked empty client close frame.
                tls.sendall(b"\x88\x80" + secrets.token_bytes(4))
    return 101


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int, required=True)
    p.add_argument("--ca", required=True)
    p.add_argument("--path")
    args = p.parse_args()
    addr = ("127.0.0.1", args.port)
    ctx, result = remove_cert_ambiguity(addr, args.ca)
    result.update({"wrong_hostname_rejected": True, "unknown_ca_rejected": True})
    if args.path:
        result["upgrade_status"] = upgrade(ctx, addr, args.path)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
