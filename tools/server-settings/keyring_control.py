"""Change the current desktop account's login keyring using its native dialogs.

Call status() and configure(passwordless) as the desktop user. Both return a
dict with backend, mode and detail. configure() blocks during a prompt and can
run on a worker thread. Modes are protected, passwordless, missing, manual,
unknown and unavailable. No keyring item or user password is read by Simba.
"""
import fcntl
import os
from pathlib import Path
import stat

from gi.repository import Gio, GLib


SECRETS = "org.freedesktop.secrets"
SERVICE = "org.freedesktop.Secret.Service"
ROOT = "/org/freedesktop/secrets"
LOGIN = ROOT + "/collection/login"
INTERNAL = "org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface"
PROMPT = "org.freedesktop.Secret.Prompt"
DBUS = "org.freedesktop.DBus"
DBUS_PATH = "/org/freedesktop/DBus"
KDE_NAMES = ("org.kde.kwalletd6", "org.kde.kwalletd5")


def _result(backend, mode, detail):
    return {"backend": backend, "mode": mode, "detail": detail}


def _call(bus, name, path, interface, method, signature=None, arguments=(), timeout=5000):
    params = GLib.Variant(signature, arguments) if signature else None
    return bus.call_sync(name, path, interface, method, params, None,
                         Gio.DBusCallFlags.NONE, timeout, None).unpack()


def _gnome_mode():
    # Only the format signature is inspected, never the stored item payloads.
    # GNOME Keyring writes GKeyFile text for a blank master password and the
    # GnomeKeyring binary envelope for an encrypted collection.
    data = Path(GLib.get_user_data_dir()) / "keyrings" / "login.keyring"
    try:
        fd = os.open(data, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid():
                return "unknown"
            signature = os.read(fd, 16)
        finally:
            os.close(fd)
    except FileNotFoundError:
        return "missing"
    except OSError:
        return "unknown"
    if signature.startswith(b"[keyring]\n"):
        return "passwordless"
    if signature.startswith(b"GnomeKeyring\n\r\x00\n"):
        return "protected"
    return "unknown"


def _gnome_status(bus, name):
    alias, = _call(bus, name, ROOT, SERVICE, "ReadAlias", "(s)", ("login",))
    mode = _gnome_mode()
    if (mode == "missing") != (alias == "/") or alias not in (LOGIN, "/"):
        mode = "unknown"
    messages = {
        "protected": "当前账号的登录密钥环受密码保护。",
        "passwordless": "当前账号的登录密钥环使用空密码，保存的秘密以明文存放。",
        "missing": "当前账号尚未建立登录密钥环。",
        "unknown": "无法确认登录密钥环的存储格式或位置，已保留原状。",
    }
    default, = _call(bus, name, ROOT, SERVICE, "ReadAlias", "(s)", ("default",))
    detail = messages[mode]
    if default not in ("/", LOGIN):
        detail += " 此账号另有默认密钥环，使用它的应用仍遵循其原有密码设置。"
    return _result("gnome", mode, detail)


def _provider(bus):
    names, = _call(bus, DBUS, DBUS_PATH, DBUS, "ListNames")
    activatable, = _call(bus, DBUS, DBUS_PATH, DBUS, "ListActivatableNames")
    available = set(names) | set(activatable)
    desktops = os.environ.get("XDG_CURRENT_DESKTOP", "").upper().split(":")
    kde = next((name for name in KDE_NAMES if name in available), None)
    if kde and ("KDE" in desktops or SECRETS not in available):
        return "kwallet", kde
    if SECRETS not in available:
        return None, None
    # Activate only the configured Secret Service. A different provider may
    # implement the standard API without supporting GNOME's password dialog.
    xml, = _call(bus, SECRETS, ROOT, "org.freedesktop.DBus.Introspectable", "Introspect")
    owner, = _call(bus, DBUS, DBUS_PATH, DBUS, "GetNameOwner", "(s)", (SECRETS,))
    if Gio.DBusNodeInfo.new_for_xml(xml).lookup_interface(INTERNAL):
        return "gnome", owner
    if kde and kde in names:
        kde_owner, = _call(bus, DBUS, DBUS_PATH, DBUS, "GetNameOwner", "(s)", (kde,))
        if kde_owner == owner:
            return "kwallet", kde
    return None, None


def _show_prompt(bus, name, path):
    # The Completed signal belongs to this calling D-Bus connection. Run a
    # private context so a worker never takes ownership of the GUI event loop.
    context = GLib.MainContext.new()
    result = []
    context.push_thread_default()
    def done(_bus, _sender, _path, _interface, _signal, params, _data):
        result.append(not params.unpack()[0])

    def vanished(_bus, _name):
        if not result:
            result.append(False)

    try:
        signal = bus.signal_subscribe(name, PROMPT, "Completed", path, None,
                                      Gio.DBusSignalFlags.NONE, done, None)
        watch = Gio.bus_watch_name_on_connection(bus, name, Gio.BusNameWatcherFlags.NONE,
                                                 None, vanished)
        try:
            _call(bus, name, path, PROMPT, "Prompt", "(s)", ("",))
            while not result:
                context.iteration(True)
            return result[0]
        finally:
            Gio.bus_unwatch_name(watch)
            bus.signal_unsubscribe(signal)
    finally:
        context.pop_thread_default()


def _create_blank_login(bus, name, attributes):
    # Only an empty secret is ever sent by Simba. Existing keyrings always
    # authenticate and change passwords in the native prompt.
    _, session = _call(bus, name, ROOT, SERVICE, "OpenSession", "(sv)",
                       ("plain", GLib.Variant("s", "")))
    try:
        blank = (session, b"", b"", "text/plain")
        path, = _call(bus, name, ROOT, INTERNAL, "CreateWithMasterPassword",
                      "(a{sv}(oayays))", (attributes, blank))
        return path == LOGIN
    finally:
        _call(bus, name, session, "org.freedesktop.Secret.Session", "Close")


def _gnome_configure(bus, name, requested):
    before = _gnome_status(bus, name)
    if before["mode"] in (requested, "unknown"):
        return before
    if before["mode"] == "missing":
        # GNOME derives the identifier from the label. Use the fixed login name
        # and leave the user's default alias and any other collections alone.
        attributes = {"org.freedesktop.Secret.Collection.Label": GLib.Variant("s", "login")}
        if requested == "passwordless":
            # Avoid creating login_1 when two settings windows first configure
            # this account at the same time. This lock lives only for the login.
            lock = Path(GLib.get_user_runtime_dir()) / "simba-login-keyring.lock"
            with os.fdopen(os.open(lock, os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW, 0o600), "wb") as guard:
                fcntl.flock(guard, fcntl.LOCK_EX)
                current = _gnome_status(bus, name)
                if current["mode"] != "missing":
                    return current
                if not _create_blank_login(bus, name, attributes):
                    return _result("gnome", "unknown", "未能确认新建的登录密钥环，请重新检查。")
                return _gnome_status(bus, name)
        _, prompt = _call(bus, name, ROOT, SERVICE, "CreateCollection", "(a{sv}s)",
                          (attributes, ""))
    else:
        # This is the same endpoint used by Seahorse's Change Password action.
        (prompt,) = _call(bus, name, ROOT, INTERNAL, "ChangeWithPrompt", "(o)", (LOGIN,))
    completed = prompt == "/" or _show_prompt(bus, name, prompt)
    after = _gnome_status(bus, name)
    if not completed:
        after["detail"] = "密钥环改密已取消或未完成。" + after["detail"]
    elif after["mode"] != requested:
        after["detail"] = "尚未达到所选的密码设置。" + after["detail"]
    return after


def _kwallet(bus, name, change):
    path = "/modules/" + name.rsplit(".", 1)[1]
    wallet, = _call(bus, name, path, "org.kde.KWallet", "localWallet")
    wallets, = _call(bus, name, path, "org.kde.KWallet", "wallets")
    if not wallet or wallet not in wallets:
        return _result("kwallet", "unavailable", "当前账号还没有本地 KDE 钱包。")
    if change:
        # KWallet returns void even on cancel. Never report a verified password
        # state, or force-close a wallet in use by other desktop applications.
        _call(bus, name, path, "org.kde.KWallet", "changePassword", "(sxs)",
              (wallet, 0, "Simba Connect"), timeout=2147483647)
    return _result("kwallet", "manual",
                   f"KDE 本地钱包「{wallet}」由系统改密对话框管理。密码型钱包可留空或设置新密码；"
                   "GPG 钱包使用其密钥的口令。KWallet 未提供免密状态查询。")


def _run(requested=None):
    if os.getuid() == 0 or os.getuid() != os.geteuid():
        return _result("none", "unavailable", "请以机器人桌面的普通登录账号打开此功能。")
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        backend, name = _provider(bus)
        if backend == "kwallet":
            _call(bus, DBUS, DBUS_PATH, DBUS, "StartServiceByName", "(su)", (name, 0))
        if backend:
            uid, = _call(bus, DBUS, DBUS_PATH, DBUS, "GetConnectionUnixUser", "(s)", (name,))
            if uid != os.getuid():
                return _result("none", "unavailable", "当前密钥环服务不属于此账号。")
        if backend == "gnome":
            return _gnome_configure(bus, name, requested) if requested else _gnome_status(bus, name)
        if backend == "kwallet":
            return _kwallet(bus, name, requested is not None)
        return _result("none", "unavailable", "当前会话没有可用的 GNOME Keyring 或 KDE 钱包改密接口。")
    except (GLib.Error, OSError) as err:
        return _result("none", "unavailable", "密钥环服务无法完成请求。" + str(err))


def status():
    return _run()


def configure(passwordless):
    """Request the current account's native password dialog and verify its result."""
    if not isinstance(passwordless, bool):
        raise TypeError("passwordless must be a boolean")
    return _run("passwordless" if passwordless else "protected")
