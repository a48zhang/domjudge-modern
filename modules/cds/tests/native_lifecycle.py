"""Verify native lifecycle wire delivery using local simulated displays only.

Use the disposable verified loopback TLS front and a CDS with the native catalog
enabled. The probe never launches or terminates an actual Presentation Client.
"""
from contextlib import ExitStack
import os
import ssl

from native_ws import Client, silent


def main():
    port = int(os.environ["DJ_TEST_NATIVE_TLS_PORT"])
    context = ssl.create_default_context(cafile=os.environ["DJ_TEST_NATIVE_TLS_CA"])
    admin = os.environ["CDS_ADMIN_TOKEN"]
    viewer = os.environ["CDS_PRESENTATION_TOKEN"]

    def connect(role, uid, token):
        return Client(context, port, role, uid, token)

    def send(sender, action, clients):
        sender.send({"type": "command", "source": "a1", "action": action, "clients": clients})

    def terminal(display, action):
        assert display.wait(lambda m: m["type"] == "command") == {
            "type": "command", "source": "a1", "action": action
        }
        try:
            display.wait(lambda m: m["type"] == "command")
        except EOFError:
            display.io.close()
            return
        raise AssertionError("more than one terminal command reached the display")

    with ExitStack() as stack:
        controller = stack.enter_context(connect("admin", "a1", admin))
        target = stack.enter_context(connect("!admin", "a2", viewer))
        other = stack.enter_context(connect("!admin", "a3", viewer))
        resolver = stack.enter_context(connect("staff", "a4", viewer))
        controller.wait(lambda m: m["type"] == "clients" and
                        {c["uid"] for c in m["clients"]} == {"a2", "a3"})
        send(other, "stop", ["a2"])
        send(controller, "stop", [])
        send(controller, "arbitrary", ["a2"])
        silent(target, "command")

        send(controller, "stop", ["a2", "A2", "a4"])
        terminal(target, "stop")
        controller.wait(lambda m: m["type"] == "clients" and
                        {c["uid"] for c in m["clients"]} == {"a3"})
        restarted = stack.enter_context(connect("!admin", "a2", viewer))
        controller.wait(lambda m: m["type"] == "clients" and
                        {c["uid"] for c in m["clients"]} == {"a2", "a3"})
        silent(restarted, "command")
        send(controller, "restart", ["a2"])
        terminal(restarted, "restart")
        silent(other, "command")
        silent(resolver, "command")
    print("Native lifecycle over verified TLS: one Stop and one Restart reached only the intended display.")


if __name__ == "__main__":
    main()
