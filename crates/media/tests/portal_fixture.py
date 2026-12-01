#!/usr/bin/env python3
"""Exercise permission, cancellation and Unix FD delivery on a private portal bus.

Run with the path to the built simba-media executable. Requires Python GI, Gst,
gst-launch, a software H.264 encoder and dbus-run-session.
"""
import importlib.util
import json
import socket
import time
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve()
BUS = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
XML = """
<node>
 <interface name="org.freedesktop.portal.ScreenCast">
  <method name="CreateSession"><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="SelectSources"><arg type="o" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="Start"><arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
  <method name="OpenPipeWireRemote"><arg type="o" direction="in"/><arg type="a{sv}" direction="in"/><arg type="h" direction="out"/></method>
 </interface>
 <interface name="org.freedesktop.portal.Session"><method name="Close"/></interface>
</node>"""


def service():
    from gi.repository import Gio, GLib
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    interfaces = Gio.DBusNodeInfo.new_for_xml(XML).interfaces
    work = Path(os.environ["XDG_RUNTIME_DIR"])
    session = PATH + "/session/fixture/one"

    def call(conn, sender, _object, _interface, method, args, invocation):
        if method == "Close":
            print("CLOSED", flush=True)
            invocation.return_value(None)
            return
        if method == "OpenPipeWireRemote":
            fds = Gio.UnixFDList.new()
            with open(os.devnull, "rb") as unused:
                fds.append(unused.fileno())
            if (work / "fixture-node").exists():
                with socket.socket(socket.AF_UNIX) as remote:
                    remote.connect(str(work / "pipewire-0"))
                    index = fds.append(remote.fileno())
            else:
                with tempfile.TemporaryFile() as granted:
                    granted.write(b"private-test-descriptor")
                    granted.seek(0)
                    index = fds.append(granted.fileno())
            invocation.return_value_with_unix_fd_list(GLib.Variant("(h)", (index,)), fds)
            return
        opts = args.unpack()[-1]
        name = sender.lstrip(":").replace(".", "_")
        handle = PATH + "/request/" + name + "/" + opts["handle_token"]
        values, code = {}, 0
        if method == "CreateSession":
            values["session_handle"] = GLib.Variant("s", session)
        if method == "SelectSources":
            assert opts["types"] == 1 and not opts["multiple"]
        if method == "Start":
            code = 1 if (work / "cancel").exists() else 0
            node_file = work / "fixture-node"
            node = int(node_file.read_text()) if node_file.exists() else 731
            values["streams"] = GLib.Variant("a(ua{sv})", [(node, {})])
        # Reply immediately, including before the method's returned handle is dispatched.
        conn.emit_signal(sender, handle, "org.freedesktop.portal.Request", "Response",
                         GLib.Variant("(ua{sv})", (code, values)))
        invocation.return_value(GLib.Variant("(o)", (handle,)))

    bus.register_object(PATH, interfaces[0], call)
    bus.register_object(session, interfaces[1], call)
    reply = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                          "RequestName", GLib.Variant("(su)", (BUS, 4)), None, Gio.DBusCallFlags.NONE, 5000)
    assert reply.unpack() == (1,), "fixture must own a private bus"
    print("READY", flush=True)
    GLib.MainLoop().run()


def read_line(stream, timeout=8):
    assert select.select([stream], [], [], timeout)[0], "fixture timed out waiting for a lifecycle event"
    return stream.readline().strip()


def live_pipewire():
    work = Path(os.environ["XDG_RUNTIME_DIR"])
    env = dict(os.environ, PIPEWIRE_RUNTIME_DIR=str(work), PIPEWIRE_REMOTE="pipewire-0")
    processes = []
    with (work / "pipewire.log").open("w+") as log:
        def start(args, overrides=None):
            process = subprocess.Popen(args, env=overrides or env, cwd=HERE.parents[3], stdout=log, stderr=log)
            processes.append(process)
            return process

        def query(*args):
            return subprocess.check_output(args, env=env, text=True, timeout=3)

        try:
            start(["pipewire"])
            for _ in range(100):
                if (work / "pipewire-0").is_socket():
                    break
                time.sleep(.03)
            start(["gst-launch-1.0", "-q", "videotestsrc", "is-live=true", "pattern=ball", "!",
                   "video/x-raw,format=RGB,width=320,height=240,framerate=15/1", "!", "pipewiresink",
                   "mode=provide", "stream-properties=props,node.name=SimbaFixture"])
            for _ in range(100):
                nodes = json.loads(query("pw-dump"))
                source = next((n for n in nodes if n.get("info", {}).get("props", {}).get("node.name") == "SimbaFixture"), None)
                if source:
                    break
                time.sleep(.03)
            assert source, "private PipeWire test node is unavailable"
            (work / "fixture-node").write_text(str(source["id"]))
            run = start(["cargo", "test", "--locked", "-p", "simba-media", "--test", "stream",
                         "real_h264_over_authenticated_quic", "--", "--ignored", "--nocapture"],
                        dict(env, SIMBA_TEST_WAYLAND_PORTAL="1", PIPEWIRE_REMOTE="no-ambient-pipewire-access"))
            linked = False
            for _ in range(300):
                if run.poll() is not None:
                    break
                if not linked:
                    inputs = query("pw-link", "-i").splitlines()
                    if len(inputs) == 1:
                        query("pw-link", "SimbaFixture:output_1", inputs[0].strip())
                        linked = True
                time.sleep(.1)
            assert linked and run.poll() == 0, "portal video did not reach the authenticated H.264 decoder"
            print("PASS  private PipeWire monitor → portal FD → H.264/RTP → pinned QUIC → RGBA")
        except BaseException:
            log.seek(0)
            sys.stderr.write(log.read()[-5000:])
            raise
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


def isolated(media, live):
    spec = importlib.util.spec_from_file_location("portal", HERE.parents[1] / "src/portal.py")
    portal = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(portal)
    service_proc = subprocess.Popen([sys.executable, "-B", HERE, "service"], stdout=subprocess.PIPE)
    command = [media, "share", "--width", "320", "--height", "240", "--encoder", "x264"]
    try:
        assert read_line(service_proc.stdout) == b"READY"
        handle = portal.Portal()
        try:
            node, fd = handle.open()
            try:
                assert node == 731 and os.read(fd, 64) == b"private-test-descriptor"
                portal.Gst.init(None)
                pipeline = portal.Gst.parse_launchv(["pipewiresrc", f"fd={fd}", f"path={node}", "!", "fakesink"])
                source = pipeline.get_by_name("pipewiresrc0")
                assert source.get_property("fd") == fd and source.get_property("path") == "731"
            finally:
                os.close(fd)
        finally:
            handle.close()
        assert read_line(service_proc.stdout) == b"CLOSED"

        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            ticket = read_line(process.stdout, 15)
            assert len(ticket) == 64, "the permitted Wayland source should issue a ticket"
        finally:
            process.terminate()
            process.wait(timeout=5)
        assert read_line(service_proc.stdout) == b"CLOSED", "stopping the ticket owner must close the portal"
        Path(os.environ["XDG_RUNTIME_DIR"], "cancel").touch()
        canceled = subprocess.run(command, capture_output=True, timeout=15)
        assert canceled.returncode != 0 and not canceled.stdout and b"canceled" in canceled.stderr
        assert read_line(service_proc.stdout) == b"CLOSED"
        print("PASS  monitor consent, selected node, restricted FD, canceled request and owner-exit cleanup")
        if live:
            Path(os.environ["XDG_RUNTIME_DIR"], "cancel").unlink()
            live_pipewire()
            assert read_line(service_proc.stdout) == b"CLOSED"
    finally:
        service_proc.terminate()
        service_proc.wait(timeout=3)


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "service":
        service()
    elif len(sys.argv) >= 3 and sys.argv[1] == "isolated":
        isolated(sys.argv[2], "--live-pipewire" in sys.argv[3:])
    elif len(sys.argv) == 2 or (len(sys.argv) == 3 and sys.argv[2] == "--live-pipewire"):
        with tempfile.TemporaryDirectory(prefix="simba-portal-") as work:
            env = dict(os.environ, XDG_RUNTIME_DIR=work, XDG_SESSION_TYPE="wayland",
                       WAYLAND_DISPLAY="simba-fixture", PYTHONDONTWRITEBYTECODE="1")
            subprocess.run(["dbus-run-session", "--", sys.executable, "-B", HERE, "isolated",
                            str(Path(sys.argv[1]).resolve()), *sys.argv[2:]], env=env, check=True, timeout=90)
    else:
        sys.exit("Usage: portal_fixture.py PATH/TO/simba-media [--live-pipewire]")
