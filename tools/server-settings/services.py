"""The local GUI and the desktop control stream share the same systemd operations."""
import json
import os
import pwd
import re
import struct
import subprocess
import tempfile
from pathlib import Path

SYSTEMCTL = "/usr/bin/systemctl"
UNIT_DIR = Path("/etc/systemd/system")
BOOT_STATES = {"enabled", "disabled"}
MAX_SERVICES = 24
MAX_FRAME = 65_536  # Big-endian u32, shared with simba_transport::control.


def unit_name(name):
    if not isinstance(name, str) or len(name) > 255 or not re.fullmatch(
        r"[A-Za-z0-9][A-Za-z0-9_.:@-]*\.service", name
    ) or name.endswith("@.service"):
        raise ValueError("请输入完整的服务名。模板服务须指定实例，例如 driver@front.service。")
    return name


def systemctl(*args, allow_missing=False):
    result = subprocess.run(
        [SYSTEMCTL, "--system", "--no-pager", "--no-ask-password", *args],
        capture_output=True, text=True, timeout=18, check=False,
    )
    if result.returncode:
        if (allow_missing and result.returncode in (1, 4) and result.stdout.strip() == "not-found"
                and not result.stderr.strip()):
            return result.stdout
        raise ValueError(result.stderr.strip() or result.stdout.strip() or "systemctl 调用失败")
    return result.stdout


def inspect(name):
    name = unit_name(name)
    out = systemctl("show", "--property=Id,LoadState,ActiveState,UnitFileState", "--", name)
    props = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if props.get("LoadState") == "not-found" or not props.get("Id"):
        raise ValueError(f"未安装服务 {name}")
    if props["Id"] != name:
        raise ValueError(f"请选择服务的正式名称 {props['Id']}")
    return {"name": name, "boot": props.get("UnitFileState") or props.get("LoadState"),
            "active": props.get("ActiveState", "unknown")}


def check_single_unit(name):
    # systemctl reads [Install] at enable/disable time. A stale daemon view
    # can omit a newly added drop-in from `systemctl cat`.
    if systemctl("show", "--property=NeedDaemonReload", "--value", "--", name).strip() != "no":
        raise ValueError("服务文件已改变，请在机器人上重新加载 systemd 配置后重试。")
    contents = systemctl("cat", "--", name)
    if not contents.strip():
        raise ValueError("无法读取服务文件，未更改开机设置。")
    section = ""
    previous = ""
    for raw in contents.splitlines():
        line = raw.strip().removeprefix("\ufeff")
        if not line or line.startswith(("#", ";")):
            continue
        line = previous + line
        if line.endswith("\\"):
            previous = line[:-1] + " "
            continue
        previous = ""
        if line.startswith("[") and line.endswith("]"):
            section = line
        elif section == "[Install]":
            key, separator, value = line.partition("=")
            if separator and key.strip() == "Also" and value.strip():
                raise ValueError("该服务配置了 Also=，切换时会连带其他服务。请在机器人上操作。")
    if previous:
        raise ValueError("无法确认服务文件最后的续行，未更改开机设置。")


def set_boot(name, enabled, start_now=False, *, remote=False):
    state = inspect(name)
    if state["boot"] not in BOOT_STATES:
        raise ValueError(f"{name} 的 unit 状态为 {state['boot']}，无法切换开机启动。")
    if remote:
        check_single_unit(name)
    if enabled:
        # --no-block queues the start without tying up the GUI waiting for a driver.
        options = ["--now", "--no-block"] if start_now else []
        systemctl(*options, "enable", "--", name)
    else:
        systemctl("disable", "--", name)
    return inspect(name)


def register(label, username, executable):
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}", label):
        raise ValueError("任务名仅支持字母、数字、下划线和连字符。")
    if not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_.-]*", username):
        raise ValueError("请输入普通系统账号。")
    try:
        account = pwd.getpwnam(username)
    except KeyError as exc:
        raise ValueError("找不到这个账号。") from exc
    if account.pw_name != username or account.pw_uid < 1000 or account.pw_uid == 65534 or account.pw_gid == 0:
        raise ValueError("请选择运行任务的普通账号。")
    if not os.path.isabs(executable) or not re.fullmatch(r"[\w./ +@-]+", executable):
        raise ValueError("请输入可执行脚本的完整路径，可含空格。参数和 ROS 环境请写入脚本。")
    script = Path(executable)
    if not script.is_file() or not os.access(script, os.X_OK):
        raise ValueError("脚本不存在或没有执行权限。")
    # Check as the service account, including directory traversal and ACLs.
    # /usr/bin/test inspects permissions without executing the supplied file.
    access = subprocess.run(["/usr/bin/test", "-r", executable, "-a", "-x", executable],
                            user=account.pw_uid, group=account.pw_gid,
                            extra_groups=os.getgrouplist(username, account.pw_gid),
                            cwd="/", timeout=5, check=False)
    if access.returncode:
        raise ValueError("所选运行账号无法读取或执行该路径。")
    name = f"simba-task-{label}.service"
    data = (f"[Unit]\nDescription=Simba task {label}\nAfter=network.target\n\n"
            f"[Service]\nType=exec\nUser={username}\nWorkingDirectory=~\n"
            f'ExecStart="{executable}"\nRestart=on-failure\nRestartSec=3\nNoNewPrivileges=yes\n\n'
            "[Install]\nWantedBy=multi-user.target\n")
    destination = UNIT_DIR / name
    if not destination.exists():
        load = systemctl("show", "--property=LoadState", "--value", "--", name, allow_missing=True).strip()
        if load != "not-found":
            raise ValueError(f"无法确认 {name} 空闲（{load or '未知状态'}），请检查已有 unit。")
    with tempfile.NamedTemporaryFile(mode="w", dir=UNIT_DIR, encoding="utf-8") as tmp:
        tmp.write(data)
        tmp.flush()
        os.fchmod(tmp.fileno(), 0o644)
        os.fsync(tmp.fileno())
        try:
            # Publish the complete file without replacing an existing unit or symlink.
            os.link(tmp.name, destination)
        except FileExistsError:
            if destination.is_symlink() or destination.read_text() != data:
                raise ValueError(f"{name} 已存在，请换一个任务名。") from None
    systemctl("daemon-reload")
    # If systemctl fails, the complete unit remains available for inspection or retry.
    return set_boot(name, True)


def grant_scope(names):
    if isinstance(names, (str, bytes)) or not 1 <= len(names) <= MAX_SERVICES:
        raise ValueError(f"请选择 1 到 {MAX_SERVICES} 个服务。")
    return list(dict.fromkeys(unit_name(name) for name in names))


def handle(request, scope):
    if request == {"operation": "list"}:
        pass
    elif (isinstance(request, dict) and set(request) == {"operation", "name", "enabled"}
          and request["operation"] == "set_boot" and request["name"] in scope
          and type(request["enabled"]) is bool):
        set_boot(request["name"], request["enabled"], remote=True)
    else:
        raise ValueError("此授权只允许读取和切换所选服务的开机启动。")
    return [inspect(name) for name in scope]


def serve(source, sink, names):
    scope = grant_scope(names)
    while True:
        header = source.read(4)
        if not header:
            return
        if len(header) != 4:
            raise ValueError("incomplete request")
        size, = struct.unpack(">I", header)
        if not 0 < size <= MAX_FRAME:
            raise ValueError("invalid request size")
        payload = source.read(size)
        if len(payload) != size:
            raise ValueError("incomplete request")
        try:
            reply = {"Ok": handle(json.loads(payload), scope)}
        except (ValueError, OSError, RecursionError, subprocess.TimeoutExpired) as exc:
            reply = {"Err": str(exc)[:2048]}
        data = json.dumps(reply, ensure_ascii=False).encode()
        if len(data) > MAX_FRAME:
            data = b'{"Err":"service status exceeds the control frame limit"}'
        sink.write(struct.pack(">I", len(data)) + data)
        sink.flush()
