"""Embedded Linux helper. It keeps portal consent, the PipeWire FD, and GStreamer together."""
import os
import signal
import sys
import uuid

try:
    import gi
    gi.require_version("Gst", "1.0")
    from gi.repository import Gio, GLib, Gst
except (ImportError, ValueError) as error:
    raise SystemExit(f"Install Python GObject and the GStreamer introspection bindings: {error}")

BUS = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
SCREENCAST = "org.freedesktop.portal.ScreenCast"
REQUEST = "org.freedesktop.portal.Request"
SESSION = "org.freedesktop.portal.Session"
READY = b"SIMBA-PORTAL-READY\n"


class OwnerClosed(Exception):
    pass


class Portal:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION)
        self.context = GLib.MainContext.default()
        self.responses = {}
        self.session = None
        self.pending = None
        self.closed = None
        self.started = False
        self.subscriptions = [
            self.bus.signal_subscribe(BUS, REQUEST, "Response", None, None,
                                      Gio.DBusSignalFlags.NONE, self.on_response),
            self.bus.signal_subscribe(BUS, SESSION, "Closed", None, None,
                                      Gio.DBusSignalFlags.NONE, self.on_closed),
            self.bus.signal_subscribe("org.freedesktop.DBus", "org.freedesktop.DBus", "NameOwnerChanged",
                                      "/org/freedesktop/DBus", BUS, Gio.DBusSignalFlags.NONE, self.on_owner),
        ]

    def on_response(self, _bus, _sender, path, _interface, _name, data):
        self.responses[path] = data.unpack()

    def on_closed(self, _bus, _sender, path, _interface, _name, _data):
        if path == self.session:
            self.closed = "desktop stopped sharing"

    def on_owner(self, _bus, _sender, _path, _interface, _name, data):
        _, previous, current = data.unpack()
        if previous and previous != current:
            self.closed = "the desktop portal restarted"

    def poll_until(self, predicate):
        while not self.closed and not predicate():
            self.context.iteration(True)
        if self.closed == "owner closed":
            raise OwnerClosed()
        if self.closed:
            raise RuntimeError(self.closed)

    def request(self, method, signature, prefix, **options):
        token = "simba" + uuid.uuid4().hex
        options["handle_token"] = GLib.Variant("s", token)
        # Listen before requesting so even a response sent alongside the method reply is retained.
        result = self.bus.call_sync(BUS, PATH, SCREENCAST, method, GLib.Variant(signature, (*prefix, options)),
                                    GLib.VariantType.new("(o)"), Gio.DBusCallFlags.NONE, 10000)
        self.pending = result.unpack()[0]
        self.poll_until(lambda: self.pending in self.responses)
        code, values = self.responses.pop(self.pending)
        self.pending = None
        if code:
            raise RuntimeError("screen sharing canceled" if code == 1 else f"screen-sharing request failed ({code})")
        return values

    def open(self):
        handle = GLib.Variant("s", "simba" + uuid.uuid4().hex)
        result = self.request("CreateSession", "(a{sv})", (), session_handle_token=handle)
        self.session = result["session_handle"]
        options = {"types": GLib.Variant("u", 1), "multiple": GLib.Variant("b", False)}
        try:
            modes = self.bus.call_sync(BUS, PATH, "org.freedesktop.DBus.Properties", "Get",
                                       GLib.Variant("(ss)", (SCREENCAST, "AvailableCursorModes")),
                                       GLib.VariantType.new("(v)"), Gio.DBusCallFlags.NONE, 3000).unpack()[0]
            if modes & 2:
                options["cursor_mode"] = GLib.Variant("u", 2)
        except GLib.Error:
            pass
        self.request("SelectSources", "(oa{sv})", (self.session,), **options)
        result = self.request("Start", "(osa{sv})", (self.session, ""))
        streams = result.get("streams", [])
        if len(streams) != 1:
            raise RuntimeError("the portal must grant one monitor")
        node = int(streams[0][0])
        reply, descriptors = self.bus.call_with_unix_fd_list_sync(
            BUS, PATH, SCREENCAST, "OpenPipeWireRemote", GLib.Variant("(oa{sv})", (self.session, {})),
            GLib.VariantType.new("(h)"), Gio.DBusCallFlags.NONE, 10000, None,
        )
        # The reply's 'h' is an index into the accompanying FD list, not an OS file descriptor.
        return node, descriptors.get(reply.unpack()[0])

    def on_control(self, _handle, _condition):
        message = os.read(0, 64)
        if message == b"START\n":
            self.started = True
            return True
        self.closed = "owner closed"
        return False

    def close(self):
        for path, interface in [(self.pending, REQUEST), (self.session, SESSION)]:
            if path:
                try:
                    self.bus.call_sync(BUS, path, interface, "Close", None, None, Gio.DBusCallFlags.NONE, 1500)
                except GLib.Error:
                    pass
        for token in self.subscriptions:
            self.bus.signal_unsubscribe(token)


def run(pipeline_args):
    if not pipeline_args or pipeline_args[0] != "pipewiresrc":
        raise ValueError("missing PipeWire capture pipeline")
    Gst.init(None)
    portal = Portal()
    GLib.io_add_watch(0, GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN | GLib.IOCondition.HUP | GLib.IOCondition.ERR,
                      portal.on_control)

    def stop():
        portal.closed = "capture interrupted"
        return False

    for sig in [signal.SIGTERM, signal.SIGINT]:
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, sig, stop)
    pipeline, fd = None, None
    try:
        node, fd = portal.open()
        pipeline = Gst.parse_launchv([pipeline_args[0], f"fd={fd}", f"path={node}", *pipeline_args[1:]])
        errors = []

        def on_message(_bus, event):
            if event.type == Gst.MessageType.ERROR:
                errors.append(event.parse_error()[0].message)
            elif event.type == Gst.MessageType.EOS:
                errors.append("the capture source ended")

        bus = pipeline.get_bus()
        bus.add_signal_watch()
        bus.connect("message", on_message)
        sys.stdout.buffer.write(READY)
        sys.stdout.buffer.flush()
        portal.poll_until(lambda: portal.started)
        if pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            raise RuntimeError("could not start the portal capture")
        portal.poll_until(lambda: bool(errors))
        raise RuntimeError(errors[0])
    finally:
        if pipeline is not None:
            pipeline.set_state(Gst.State.NULL)
        try:
            if fd is not None:
                os.close(fd)
        finally:
            portal.close()


if __name__ == "__main__":
    try:
        run(sys.argv[1:])
    except OwnerClosed:
        pass
    except (GLib.Error, KeyError, OSError, RuntimeError, ValueError) as error:
        sys.exit(f"Wayland screen capture: {error}")
