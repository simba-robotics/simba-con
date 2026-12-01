"""Own an already-provisioned EVDI card as a fixed-resolution display sink."""
import ctypes as c
import ctypes.util
import fcntl
import os
import re
import select
import signal
import sys
import time
from pathlib import Path

# CEA-861 720p60 and 1080p60 detailed timings. Values are in pixels and lines.
TIMINGS = {
    "1280x720": (7425, 1280, 370, 720, 30, 110, 40, 5, 5),
    "1920x1080": (14850, 1920, 280, 1080, 45, 88, 44, 4, 5),
}


def edid_for(size):
    if size not in TIMINGS:
        raise ValueError("EVDI profiles: 1280x720 or 1920x1080, both at 60 Hz")
    clock, w, hb, h, vb, hf, hs, vf, vs = TIMINGS[size]
    edid = bytearray(128)
    edid[0:8] = bytes.fromhex("00 ff ff ff ff ff ff 00")
    edid[8:10] = ((19 << 10) | (13 << 5) | 2).to_bytes(2, "big")  # SMB
    edid[10:12] = (1).to_bytes(2, "little")
    edid[16:25] = bytes([1, 36, 1, 4, 0x80, 51, 29, 120, 0x06])
    # Standard sRGB chromaticity coordinates.
    edid[25:35] = bytes.fromhex("ee 91 a3 54 4c 99 26 0f 50 54")
    edid[38:54] = bytes([1, 1] * 8)
    dtd = bytearray(18)
    dtd[:2] = clock.to_bytes(2, "little")
    dtd[2:12] = bytes([w & 255, hb & 255, (w >> 8) << 4 | hb >> 8,
                        h & 255, vb & 255, (h >> 8) << 4 | vb >> 8,
                        hf & 255, hs & 255, (vf & 15) << 4 | vs & 15,
                        (hf >> 8) << 6 | (hs >> 8) << 4 | (vf >> 4) << 2 | vs >> 4])
    dtd[12:15] = bytes([510 & 255, 290 & 255, 0x11])
    dtd[17] = 0x1e
    edid[54:72] = dtd
    edid[72:90] = b"\0\0\0\xfc\0Simba Virtual"
    # EDID range descriptor (vertical Hz, horizontal kHz, max clock * 10MHz).
    edid[90:108] = bytes.fromhex("00 00 00 fd 00 3b 3d 2c 46 0f 01 0a 20 20 20 20 20 20")
    edid[108:126] = bytes.fromhex("00 00 00 10 00") + bytes(13)
    edid[127] = (-sum(edid[:127])) & 255
    return bytes(edid)


def bind(lib, symbol, args, result=None):
    fn = getattr(lib, symbol)
    fn.argtypes, fn.restype = args, result
    return fn


def connector_probe(path, connectors):
    # A headless seat may have no display server to enumerate modes on hotplug.
    # Query the advertised modes and EDID through the public DRM mode API.
    drm = c.CDLL("libdrm.so.2")
    query = bind(drm, "drmModeGetConnector", [c.c_int, c.c_uint32], c.c_void_p)
    release = bind(drm, "drmModeFreeConnector", [c.c_void_p])
    fd = os.open(path, os.O_RDWR | os.O_CLOEXEC)
    try:
        for connector in connectors:
            result = query(fd, int((connector / "connector_id").read_text().strip()))
            if result: release(result)
    finally:
        os.close(fd)


class EventContext(c.Structure):
    # libevdi 1.14/1.15 event callbacks are all optional for a display sink.
    _fields_ = [(name, c.c_void_p) for name in (
        "dpms", "mode", "update", "crtc", "cursor_set", "cursor_move", "ddcci", "user_data")]


def serve(path, size):
    m = re.fullmatch(r"/dev/dri/card(0|[1-9][0-9]?)", path)
    if not m or int(m[1]) >= 64:
        raise ValueError("select an existing dedicated EVDI /dev/dri/cardN (index below 64)")
    n = int(m[1])
    identity = edid_for(size)
    syscard = Path("/sys/class/drm") / f"card{n}"
    driver = (syscard / "device/driver").resolve()
    if driver.name != "evdi":
        raise ValueError(f"{path} is not an EVDI card")
    # Serialize Simba owners across users on this specific kernel node.
    # The lock descriptor is automatically closed at process exit.
    # Lock the sysfs directory: an extra DRM-node open can acquire DRM master.
    lock = os.open(syscard, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    candidates = list(syscard.parent.glob(f"card{n}-*"))
    connector_probe(path, candidates)
    if not candidates or any((p / "status").read_text().strip() not in ("disconnected", "unknown")
                             or (p / "edid").read_bytes() for p in candidates):
        raise ValueError("card is in use or exposes no disconnected connector")
    library = ctypes.util.find_library("evdi")
    if not library:
        raise ValueError("install the distro libevdi runtime and matching kernel module")
    lib = c.CDLL(library)
    version = (c.c_int * 3)()
    bind(lib, "evdi_get_lib_version", [c.POINTER(c.c_int)])(version)
    if version[0] != 1 or version[1] not in (14, 15):
        raise ValueError(f"unsupported libevdi ABI {version[0]}.{version[1]}; requires 1.14 or 1.15")
    if bind(lib, "evdi_check_device", [c.c_int], c.c_int)(n) != 0:
        raise ValueError("selected card is not a recognized EVDI device")
    opening = bind(lib, "evdi_open", [c.c_int], c.c_void_p)
    connect = bind(lib, "evdi_connect2", [c.c_void_p, c.c_void_p, c.c_uint, c.c_uint32, c.c_uint32])
    close = bind(lib, "evdi_close", [c.c_void_p])
    disconnect = bind(lib, "evdi_disconnect", [c.c_void_p])
    eventfd = bind(lib, "evdi_get_event_ready", [c.c_void_p], c.c_int)
    events = bind(lib, "evdi_handle_events", [c.c_void_p, c.POINTER(EventContext)])
    handle = opening(n)
    if not handle:
        raise ValueError("EVDI card could not be opened by this user")
    running = True
    def stop(*_):
        nonlocal running
        running = False
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    owned = False
    try:
        width, height = map(int, size.split("x"))
        data = c.create_string_buffer(identity)
        connect(handle, data, len(identity), width * height, width * height * 60)
        connector_probe(path, candidates)
        for _ in range(60):
            accepted = [p for p in candidates if (p / "status").read_text().strip() == "connected"
                        and (p / "edid").read_bytes() == identity]
            if len(accepted) == 1:
                owned = True
                break
            if not running: return
            time.sleep(0.05)
        else:
            raise ValueError("DRM did not confirm the requested EDID; check EVDI driver and permissions")
        print(f"{accepted[0].name} {size}@60", flush=True)
        context = EventContext()
        fd = eventfd(handle)
        if fd < 0:
            raise ValueError("no EVDI event descriptor")
        while running:
            ready, _, _ = select.select([fd], [], [], 0.25)
            if ready:
                events(handle, c.byref(context))
    finally:
        if owned:
            disconnect(handle)
            connector_probe(path, candidates)
        close(handle)
        os.close(lock)


if __name__ == "__main__":
    try:
        if len(sys.argv) != 3:
            raise ValueError("evdi /dev/dri/cardN 1280x720|1920x1080")
        serve(*sys.argv[1:])
    except (OSError, AttributeError, ValueError) as error:
        sys.exit(str(error))
