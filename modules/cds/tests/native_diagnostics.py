"""Verify native capture request/reply affinity over a disposable loopback CDS.

The fixture generates an image with FFmpeg and uses fake logs. It does not
open any real display, log file, or image.
"""
import base64
from contextlib import ExitStack
import os
import random
import ssl
import struct
import subprocess

from native_ws import Client, silent


class FixtureClient(Client):
    def frame(self, opcode, data):
        if len(data) <= 65535:
            return super().frame(opcode, data)
        mask = os.urandom(4)
        header = bytes((0x80 | opcode, 0xff)) + struct.pack("!Q", len(data))
        self.io.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def jpeg():
    width = height = 448
    ppm = f"P6\n{width} {height}\n255\n".encode() + random.Random(11).randbytes(width * height * 3)
    return subprocess.run(
        ["ffmpeg", "-v", "error", "-f", "image2pipe", "-vcodec", "ppm", "-i", "pipe:0",
         "-frames:v", "1", "-vcodec", "mjpeg", "-q:v", "4", "-f", "image2pipe", "pipe:1"],
        input=ppm, stdout=subprocess.PIPE, check=True,
    ).stdout


def main():
    port = int(os.environ["DJ_TEST_NATIVE_TLS_PORT"])
    context = ssl.create_default_context(cafile=os.environ["DJ_TEST_NATIVE_TLS_CA"])
    admin = os.environ["CDS_ADMIN_TOKEN"]
    viewer = os.environ["CDS_PRESENTATION_TOKEN"]
    fake_log = base64.b64encode(b"synthetic log line\n").decode()
    picture = jpeg()
    fake_image = base64.b64encode(picture).decode()
    assert picture.startswith(b"\xff\xd8") and picture.endswith(b"\xff\xd9")
    assert len(fake_image) > 64 * 1024

    def connect(role, uid, token):
        return FixtureClient(context, port, role, uid, token)

    def request(controller, kind):
        controller.send({"type": "command", "source": "a5", "action": kind,
                         "clients": ["a2", "A2"]})

    def received_request(display, kind):
        assert display.wait(lambda m: m["type"] == "command") == {
            "type": "command", "source": "a1", "action": kind
        }

    def report(client, kind, key, data, target):
        # Always claim the selected display's UID, including on the wrong socket.
        client.send({"type": kind, "source": "a2", "target": target, key: data})

    def received_report(controller, kind, key, data):
        assert controller.wait(lambda m: m["type"] in ("log", "snapshot")) == {
            "type": kind, "source": "a2", "target": "a1", key: data
        }

    with ExitStack() as stack:
        controller = stack.enter_context(connect("admin", "a1", admin))
        target = stack.enter_context(connect("!admin", "a2", viewer))
        other = stack.enter_context(connect("!admin", "a3", viewer))
        observer = stack.enter_context(connect("admin", "a5", admin))
        controller.wait(lambda m: m["type"] == "clients" and
                        {c["uid"] for c in m["clients"]} == {"a2", "a3"})
        request(controller, "log")
        received_request(target, "log")
        silent(other, "command")

        report(target, "snapshot", "image", fake_image, "a1")  # wrong kind
        report(other, "log", "data", fake_log, "a1")  # wrong socket, forged source UID
        report(target, "log", "data", fake_log, "a5")  # wrong requester
        silent(controller, "snapshot")
        silent(controller, "log")
        silent(observer, "log")
        report(target, "log", "data", fake_log, "a1")
        received_report(controller, "log", "data", fake_log)
        report(target, "log", "data", fake_log, "a1")  # consumed already
        silent(controller, "log")

        request(controller, "snapshot")
        received_request(target, "snapshot")
        report(target, "snapshot", "image", fake_image, "a1")
        received_report(controller, "snapshot", "image", fake_image)
        silent(observer, "snapshot")

        request(controller, "log")
        received_request(target, "log")
        target.__exit__(None, None, None)
        controller.wait(lambda m: m["type"] == "clients" and
                        {c["uid"] for c in m["clients"]} == {"a3"})
        renewed = stack.enter_context(connect("!admin", "a2", viewer))
        report(renewed, "log", "data", fake_log, "a1")
        silent(controller, "log")

    print(f"Native TLS diagnostics: synthetic log and JPEG ({len(picture)} bytes) arrived only at the requester.")


if __name__ == "__main__":
    main()
