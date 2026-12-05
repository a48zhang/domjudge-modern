"""Native Resolver wire acceptance against a disposable TLS-loopback CDS.

Use the local TLS front from conformance/clients/run-resolver-remote.sh hold.
Seed the restricted Resolver projection for 'public-native-fixture' and
'private-native-fixture'. Keep 'public-only-native-fixture' out of that projection. Run with DJ_TEST_NATIVE_TLS_PORT,
DJ_TEST_NATIVE_TLS_CA, CDS_ADMIN_TOKEN and CDS_PRESENTATION_TOKEN.
For Admin/Display coverage also provide DJ_TEST_NATIVE_CATALOG_ZIP and
DJ_TEST_NATIVE_FIXTURE_CLASSES (comma-separated) matching the disposable CDS startup settings.
Set CDS_RESTRICTED_WEBHOOK_TOKEN to also test timed presentations from a disposable contest.
"""
import base64
from datetime import datetime, timedelta, timezone
import hashlib
from http.client import HTTPSConnection
import json
import os
import secrets
import select
import socket
import ssl
import struct
import time
from contextlib import ExitStack


PUBLIC = "public-native-fixture"
PRIVATE = "private-native-fixture"
PUBLIC_ONLY = "public-only-native-fixture"
ACTIVE = "org.icpc.tools.presentation.contest.resolver.ui"


class Client:
    def __init__(self, context, port, role, uid, token, version="1.0", expected=101):
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        accept = base64.b64encode(hashlib.sha1(
            (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()
        ).digest()).decode()
        self.io = context.wrap_socket(socket.create_connection(("127.0.0.1", port), 5), server_hostname="localhost")
        self.buf = b""
        headers = [
            f"GET /presentation/ws?name=Fixture-{uid}&uid={uid}&role={role}&version={version} HTTP/1.1",
            f"Host: localhost:{port}",
            "Connection: Upgrade",
            "Upgrade: websocket",
            "Sec-WebSocket-Version: 13",
            f"Sec-WebSocket-Key: {key}",
        ]
        if token is not None:
            basic = base64.b64encode(f"fixture:{token}".encode()).decode()
            headers.append(f"Authorization: Basic {basic}")
        self.io.sendall(("\r\n".join(headers) + "\r\n\r\n").encode())
        while b"\r\n\r\n" not in self.buf:
            chunk = self.io.recv(4096)
            if not chunk:
                raise EOFError("incomplete TLS upgrade response")
            self.buf += chunk
        raw, self.buf = self.buf.split(b"\r\n\r\n", 1)
        head, *fields = raw.decode("ascii").split("\r\n")
        assert int(head.split()[1]) == expected, head
        fields = {k.lower(): v for line in fields for k, v in [line.split(": ", 1)]}
        if expected != 101:
            if expected == 401:
                assert fields["www-authenticate"].startswith("Basic ")
            self.io.close()
        else:
            assert fields["sec-websocket-accept"] == accept
            assert fields["upgrade"].lower() == "websocket"

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.io.fileno() != -1:
            try:
                self.frame(8, b"")
            finally:
                self.io.close()

    def frame(self, opcode, data):
        mask = secrets.token_bytes(4)
        n = len(data)
        if n < 126:
            head = bytes((0x80 | opcode, 0x80 | n))
        else:
            head = bytes((0x80 | opcode, 0x80 | 126)) + struct.pack("!H", n)
        self.io.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def send(self, data):
        self.frame(1, json.dumps(data, separators=(",", ":")).encode())

    def read(self, n, deadline):
        while len(self.buf) < n:
            expires = max(0, deadline - time.monotonic())
            if not self.io.pending() and not select.select([self.io], [], [], expires)[0]:
                raise TimeoutError()
            chunk = self.io.recv(4096)
            if not chunk:
                raise EOFError()
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def wait(self, predicate, timeout=5):
        until = time.monotonic() + timeout
        while True:
            opcode, length = self.read(2, until)
            assert not length & 0x80
            if length == 126:
                length = struct.unpack("!H", self.read(2, until))[0]
            elif length == 127:
                length = struct.unpack("!Q", self.read(8, until))[0]
            payload = self.read(length, until)
            if opcode & 0x0F == 8:
                raise EOFError()
            if opcode & 0x0F == 9:
                self.frame(10, payload)
                continue
            if opcode & 0x0F != 1:
                continue
            value = json.loads(payload)
            if value["type"] == "ping":
                self.send({"type": "ping", "time": time.time_ns() // 1_000_000})
            if predicate(value):
                return value


def silent(client, kind="properties"):
    try:
        client.wait(lambda m: m["type"]==kind, timeout=0.25)
    except TimeoutError:
        return
    raise AssertionError(f"unexpected native {kind} update")


def verify_timed(context, port, controller, first, second, resolver, summary, logo, webhook):
    contest = "native-timed-presentation-fixture"
    for client, uid in ((first, "c2"), (second, "c3")):
        client.send({"type":"info","source":uid,"contest.ids":[contest]})
    controller.wait(lambda m: m["type"]=="clients" and
                    sum(c.get("contest.ids")==[contest] for c in m["clients"])==2)
    start = datetime.now(timezone.utc) + timedelta(seconds=3)
    with_tls = HTTPSConnection("localhost", port, context=context, timeout=5)
    try:
        with_tls.request("POST", "/api/cds/webhooks/restricted",
            body=json.dumps({"contest_id":contest,"notifications":[{"type":"contests","id":contest,
                "data":{"id":contest,"name":"Native timing fixture",
                        "start_time":start.isoformat(),"duration":"0:00:04.000"}}]}),
            headers={"Webhook-Token":webhook,"Content-Type":"application/json"})
        assert with_tls.getresponse().status == 204
    finally:
        with_tls.close()

    def timed(sender, ids, when, selector):
        sender.send({"type":"properties","clients":ids,
                     "props":{f"time:{when}:presentation":selector}})
    def selected(client, selector):
        assert client.wait(lambda m:m["type"]=="properties", timeout=8)["props"] == {
            "presentation":selector
        }

    summary_selector, logo_selector = f"1000|{summary}", f"1000|{logo}"
    timed(first, ["c3"], "0", logo_selector)
    timed(controller, ["c2"], "+10", logo_selector)
    timed(controller, ["c2"], "0", "1000|org.icpc.tools.presentation.NotAllowlisted")
    scheduled = time.monotonic()
    timed(controller, ["c2", "c4"], "0", summary_selector)
    timed(controller, ["c3"], "1000e", logo_selector)
    silent(first)
    silent(second)
    selected(first, summary_selector)
    assert time.monotonic() - scheduled >= 1.5
    silent(second)
    selected(second, logo_selector)
    assert time.monotonic() - scheduled >= 4.5
    silent(first)
    silent(resolver)
    print("TLS native Admin clock: elapsed and end-relative scenes routed only to their intended displays.")


def main():
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=os.environ["DJ_TEST_NATIVE_TLS_CA"])
    port = int(os.environ["DJ_TEST_NATIVE_TLS_PORT"])
    admin = os.environ["CDS_ADMIN_TOKEN"]
    presentation = os.environ["CDS_PRESENTATION_TOKEN"]

    def connect(role, uid, token, **kw):
        return Client(context, port, role, uid, token, **kw)

    connect("staff", "1", None, expected=401)
    connect("presAdmin", "1", presentation, expected=403)
    connect("staff", "0", presentation, expected=400)
    connect("staff", "1", presentation, version="2.0", expected=400)
    with ExitStack() as stack:
        host = stack.enter_context(connect("presAdmin", "11", admin))
        v1 = stack.enter_context(connect("staff", "ab", presentation))
        v2 = stack.enter_context(connect("staff", "ac", presentation))
        v3 = stack.enter_context(connect("staff", "ad", admin))
        v1.send({"type":"info","source":"ab","client.type":"resolver","contest.ids":[PUBLIC]})
        member = host.wait(lambda m: m["type"]=="clients" and len(m["clients"]) == 3
                           and any(c.get("client.type")=="resolver" for c in m["clients"]))
        assert {m["uid"] for m in member["clients"]} == {"ab","ac","ad"}

        def change(sender, clients, contest):
            sender.send({"type":"properties","clients":clients,"props":{ACTIVE:contest,"unrelated":"must not propagate"}})

        change(v1, ["ac"], PUBLIC)
        silent(v2)
        change(host, [], PUBLIC)
        silent(v1)
        change(host, ["ab"], PUBLIC)
        assert v1.wait(lambda m:m["type"]=="properties") == {"type":"properties","props":{ACTIVE:PUBLIC}}
        silent(v2)
        change(host, ["ab","ad"], PRIVATE)
        assert v3.wait(lambda m:m["type"]=="properties")["props"] == {ACTIVE:PRIVATE}
        assert v1.wait(lambda m:m["type"]=="properties")["props"] == {ACTIVE:PRIVATE}
        change(host, ["ab"], PUBLIC_ONLY)
        silent(v1)

        v2.__exit__(None,None,None)
        member = host.wait(lambda m:m["type"]=="clients" and len(m["clients"])==2)
        assert {m["uid"] for m in member["clients"]} == {"ab","ad"}

    catalog_path = os.environ.get("DJ_TEST_NATIVE_CATALOG_ZIP")
    if catalog_path:
        logo, summary = os.environ["DJ_TEST_NATIVE_FIXTURE_CLASSES"].split(",")
        selector = f"1100|{logo}"
        second_selector = f"1100|{summary}"
        connect("admin", "c0", presentation, expected=403)
        connect("!admin", "c0", admin, expected=403)
        with ExitStack() as stack:
            controller = stack.enter_context(connect("admin", "c1", admin))
            first = stack.enter_context(connect("!admin", "c2", presentation))
            second = stack.enter_context(connect("!admin", "c3", presentation))
            resolver = stack.enter_context(connect("staff", "c4", presentation))
            first.send({"type":"info","source":"c2","client.type":"presentation"})
            clients = controller.wait(lambda m: m["type"]=="clients" and
                    {c["uid"] for c in m["clients"]}=={"c2","c3"} and
                    any(c.get("client.type")=="presentation" for c in m["clients"]))
            assert "c4" not in {c["uid"] for c in clients["clients"]}
            first.send({"type":"pres_list"})
            silent(first, "pres_list")
            controller.send({"type":"pres_list"})
            catalog = controller.wait(lambda m: m["type"]=="pres_list")
            with open(catalog_path,"rb") as source:
                original=source.read()
            assert base64.b64decode(catalog["file"],validate=True)==original

            def select_presentation(sender, clients, value):
                sender.send({"type":"properties","clients":clients,
                            "props":{"presentation":value,"unrelated":"true"}})

            select_presentation(first,["c3"],selector)
            silent(second)
            select_presentation(controller,["c2"],selector+"|"+logo)
            silent(first)
            select_presentation(controller,["c2"],"1100|org.icpc.tools.presentation.NotAllowlisted")
            silent(first)
            select_presentation(controller,["c2","c4"],selector)
            actual=first.wait(lambda m:m["type"]=="properties")
            assert actual=={"type":"properties","props":{"presentation":selector}}
            silent(second)
            select_presentation(controller,["c3"],second_selector)
            assert second.wait(lambda m:m["type"]=="properties") == {
                "type":"properties","props":{"presentation":second_selector}
            }
            silent(first)
            silent(resolver)

            def visibility(sender, uid, hidden):
                sender.send({"type":"properties","clients":[uid],"props":{"hidden":hidden}})

            visibility(first, "c3", "true")
            silent(second)
            visibility(controller, "c3", "false")
            silent(second)
            for hidden in ("true", ""):
                visibility(controller, "c2", hidden)
                assert first.wait(lambda m:m["type"]=="properties") == {
                    "type":"properties","props":{"hidden":hidden}
                }
                silent(second)
            silent(resolver)
            default = f"1000|{summary}"
            controller.send({"type":"properties","clients":[],"props":{"default:presentation":default}})
            controller.send({"type":"pres_list"})
            controller.wait(lambda m:m["type"]=="pres_list")
            silent(first)
            silent(second)

            def receive(client, prop, expected):
                assert client.wait(lambda m:m["type"]=="properties")["props"] == {prop:expected}

            new_display = stack.enter_context(connect("!admin", "c5", presentation))
            receive(new_display, "presentation", default)
            visibility(controller, "c2", "true")
            receive(first, "hidden", "true")
            first.__exit__(None,None,None)
            controller.wait(lambda m:m["type"]=="clients" and
                            "c2" not in {c["uid"] for c in m["clients"]})
            rejoined = stack.enter_context(connect("!admin", "c2", presentation))
            receive(rejoined, "presentation", selector)
            receive(rejoined, "hidden", "true")
            controller.send({"type":"properties","clients":["c2"]})
            controller.send({"type":"pres_list"})
            controller.wait(lambda m:m["type"]=="pres_list")
            silent(rejoined)
            rejoined.__exit__(None,None,None)
            controller.wait(lambda m:m["type"]=="clients" and
                            "c2" not in {c["uid"] for c in m["clients"]})
            reset = stack.enter_context(connect("!admin", "c2", presentation))
            receive(reset, "presentation", default)
            silent(reset)
            second.__exit__(None,None,None)
            controller.wait(lambda m:m["type"]=="clients" and
                            "c3" not in {c["uid"] for c in m["clients"]})
            other = stack.enter_context(connect("!admin", "c3", presentation))
            receive(other, "presentation", second_selector)
            if webhook := os.environ.get("CDS_RESTRICTED_WEBHOOK_TOKEN"):
                verify_timed(context, port, controller, reset, other, resolver, summary, logo, webhook)
        print("TLS native Admin: selection, Hide/Show, saved settings, and default/reset on reconnect passed.")

    print("TLS native presentation: Basic role boundaries, membership, targeted UI updates in the Resolver projection and disconnect passed.")


if __name__ == "__main__":
    main()
