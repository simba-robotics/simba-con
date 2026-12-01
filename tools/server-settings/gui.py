"""Local, unprivileged desktop settings for a systemd robot."""
import json
import os
from pathlib import Path
import pwd
import queue
import re
import subprocess
import sys
import threading

try:
    import tkinter as tk
    from tkinter import filedialog, messagebox, simpledialog, ttk
except ImportError:
    sys.exit("请安装 Python 的 Tk 图形组件（Ubuntu 软件包 python3-tk）。")

sys.path.insert(0, str(Path(__file__).resolve().parent))
import autologin
import services

PKEXEC = "/usr/bin/pkexec"
HELPER = "/usr/lib/simba-connect/server-settings/admin.py"


def admin(*args):
    proc = subprocess.run([PKEXEC, "--disable-internal-agent", HELPER, *args],
                          stdin=subprocess.DEVNULL, capture_output=True, text=True)
    if proc.returncode:
        raise ValueError(proc.stderr.strip() or "管理员授权已取消。")
    return json.loads(proc.stdout)


def keyring(passwordless=None):
    try:
        import keyring_control
    except ImportError as exc:
        raise ValueError("请安装 Python 的 GObject 组件（Ubuntu 软件包 python3-gi）。") from exc
    return keyring_control.status() if passwordless is None else keyring_control.configure(passwordless)


def theme(root):
    bg, fg, muted, border = "#121418", "#f4f1ea", "#b8b9bd", "#41444b"
    accent, field = "#ff3047", "#090a0c"
    style = ttk.Style(root)
    style.theme_use("clam")
    root.configure(background=bg)
    style.configure(".", background=bg, foreground=fg, bordercolor=border,
                    lightcolor=border, darkcolor=border, focuscolor=accent)
    style.configure("TNotebook", borderwidth=0, tabmargins=0)
    style.configure("TNotebook.Tab", padding=(14, 8), foreground=muted)
    style.map("TNotebook.Tab", background=[("selected", fg), ("active", border)],
              foreground=[("selected", field), ("active", fg)])
    style.configure("TButton", padding=(10, 6))
    style.map("TButton", background=[("pressed", "#34373e"), ("active", "#292b31")])
    style.configure("Primary.TButton", background=accent, foreground=field, bordercolor=accent)
    style.map("Primary.TButton", background=[("disabled", bg), ("active", "#ff6475")],
              bordercolor=[("disabled", border)], foreground=[("disabled", muted), ("active", field)])
    for widget in ("TEntry", "TCombobox"):
        style.configure(widget, fieldbackground=field, foreground=fg, insertcolor=fg, padding=6)
        style.map(widget, fieldbackground=[("readonly", field)], foreground=[("readonly", fg)])
    root.option_add("*TCombobox*Listbox.background", field)
    root.option_add("*TCombobox*Listbox.foreground", fg)
    style.configure("Status.TLabel", foreground="#66e6a4")
    style.configure("Muted.TLabel", foreground=muted)
    style.configure("Error.TLabel", foreground="#ff939f")


def entry(frame, label, value=""):
    ttk.Label(frame, text=label).pack(anchor="w")
    field = ttk.Entry(frame)
    field.insert(0, value)
    field.pack(fill="x", pady=(3, 8))
    return field


def actions(frame, *items, primary=False):
    bar = ttk.Frame(frame)
    bar.pack(fill="x", pady=(4, 12))
    for index, (caption, action) in enumerate(items):
        style = "Primary.TButton" if primary and index == 0 else "TButton"
        ttk.Button(bar, text=caption, command=action, style=style).pack(side="left", padx=(0, 6))
    return bar


class Settings:
    def __init__(self, root):
        self.root = root
        self.events = queue.Queue()
        self.busy = False
        self.grant = None
        self.account = pwd.getpwuid(os.getuid()).pw_name
        self.note = tk.StringVar()
        self.boot = tk.StringVar(value="正在读取…")
        self.login = tk.StringVar(value="尚未读取")
        self.wallet = tk.StringVar(value="尚未读取")
        self.ticket = tk.StringVar()
        self.grant_note = tk.StringVar()
        self.visited = set()

        theme(root)
        root.title("Simba 机器人设置")
        root.minsize(560, 410)
        frame = ttk.Frame(root, padding=16)
        frame.pack(fill="both", expand=True)
        self.tabs = ttk.Notebook(frame)
        self.tabs.pack(fill="both", expand=True)
        service, desktop, secrets = [ttk.Frame(self.tabs, padding=14) for _ in range(3)]
        for page, title in [(service, "开机服务"), (desktop, "桌面登录"), (secrets, "密钥环")]:
            self.tabs.add(page, text=title)

        self.unit = entry(service, "系统服务", "simba-server.service")
        self.unit_name = tk.StringVar(value=self.unit.get())
        self.unit.configure(textvariable=self.unit_name)
        self.unit.bind("<Return>", lambda _: self.inspect())
        self.boot_label = ttk.Label(service, textvariable=self.boot)
        self.boot_label.pack(anchor="w", pady=(0, 5))
        toggles = actions(service, ("启用并启动", lambda: self.change_boot(True)),
                ("取消开机启动", lambda: self.change_boot(False)), ("刷新", self.inspect), primary=True)
        self.start, self.disable = toggles.winfo_children()[:2]
        self.unit_name.trace_add("write", self.unit_edited)
        ttk.Separator(service).pack(fill="x", pady=6)
        actions(service, ("添加启动脚本…", self.new_task), ("授权客户端…", self.new_grant))
        ttk.Label(service, textvariable=self.grant_note).pack(anchor="w")
        self.grant_box = ttk.Frame(service)
        ttk.Entry(self.grant_box, textvariable=self.ticket, state="readonly").pack(fill="x")
        actions(self.grant_box, ("经桌面剪贴板发送", self.send_ticket), ("撤销授权", self.revoke))

        self.user = entry(desktop, "自动登录的本机账号", self.account)
        self.session = ttk.Combobox(desktop, state="readonly")
        ttk.Label(desktop, textvariable=self.login, wraplength=500).pack(anchor="w", pady=5)
        actions(desktop, ("启用自动登录", self.enable_login), ("撤销自动登录", self.undo_login),
                ("读取管理员状态", lambda: self.run(lambda: admin("autologin-status"), self.show_login)))

        ttk.Label(secrets, text=f"当前桌面账号   {self.account}").pack(anchor="w")
        ttk.Label(secrets, textvariable=self.wallet, wraplength=500).pack(anchor="w", pady=12)
        actions(secrets, ("设置免密…", lambda: self.change_wallet(True)),
                ("设置密码…", lambda: self.change_wallet(False)),
                ("刷新", lambda: self.run(keyring, self.show_wallet)))
        ttk.Label(frame, textvariable=self.note, wraplength=520).pack(anchor="w", pady=(8, 0))
        self.tabs.bind("<<NotebookTabChanged>>", self.open_tab)
        root.protocol("WM_DELETE_WINDOW", self.close)
        self.timer = root.after(50, self.poll)
        self.open_tab()

    def run(self, work, show):
        if self.busy:
            self.note.set("请先完成当前操作。")
            return
        self.busy = True
        self.note.set("处理中…")

        def worker():
            try:
                value = work()
            except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as exc:
                self.events.put((self.finish, (self.note.set, str(exc))))
            else:
                self.events.put((self.finish, (show, value)))
        threading.Thread(target=worker, daemon=True).start()

    def finish(self, show, value):
        self.busy = False
        self.note.set("")
        show(value)
        self.open_tab()

    def poll(self):
        while not self.events.empty():
            handler, args = self.events.get_nowait()
            handler(*args)
        self.timer = self.root.after(60, self.poll)

    def open_tab(self, _event=None):
        idx = self.tabs.index("current")
        if idx in self.visited or self.busy:
            return
        self.visited.add(idx)
        if idx == 0:
            self.inspect()
        elif idx == 1:
            self.run(autologin.status, self.show_login)
        else:
            self.run(keyring, self.show_wallet)

    def unit_edited(self, *_args):
        self.boot.set("")
        self.start.state(["!disabled"])
        self.disable.state(["!disabled"])

    def show_service(self, record):
        name = record["name"]
        self.unit_name.set(name)
        switchable = record["boot"] in services.BOOT_STATES
        if not switchable or (record["boot"] == "enabled" and record["active"] == "active"):
            self.start.state(["disabled"])
        if record["boot"] != "enabled":
            self.disable.state(["disabled"])
        boot = {"enabled": "已启用", "disabled": "已关闭"}.get(record["boot"], record["boot"])
        active = {"active": "运行中", "inactive": "已停止", "activating": "正在启动",
                  "failed": "失败"}.get(record["active"], record["active"])
        self.boot_label.configure(style={"active": "Status.TLabel", "failed": "Error.TLabel"}.get(
            record["active"], "Muted.TLabel"))
        self.boot.set(f"●  {active}     ·     开机启动 {boot}")

    def inspect(self):
        name = self.unit.get().strip()
        self.boot.set("")
        self.run(lambda: services.inspect(name), self.show_service)

    def change_boot(self, enabled):
        name = self.unit.get().strip()
        self.run(lambda: admin("enable-now" if enabled else "disable", name), self.show_service)

    def new_task(self):
        win = tk.Toplevel(self.root)
        win.title("添加启动脚本")
        win.transient(self.root)
        f = ttk.Frame(win, padding=12)
        f.pack(fill="both", expand=True)
        name = entry(f, "任务名")
        user = entry(f, "运行账号", self.account)
        script = entry(f, "可执行文件或脚本的绝对路径")

        def browse():
            path = filedialog.askopenfilename(parent=win)
            if path:
                script.delete(0, "end")
                script.insert(0, path)

        def submit():
            fields = (name.get().strip(), user.get().strip(), script.get())
            win.destroy()
            self.run(lambda: admin("register", *fields), self.show_service)

        actions(f, ("选择文件…", browse), ("添加并启用", submit), ("取消", win.destroy))
        win.grab_set()
        name.focus_set()

    def show_login(self, record):
        self.login.set("  ·  ".join(s for s in [record["manager"].upper(), record["username"],
                                               record["message"]] if s))
        if record["username"]:
            self.user.delete(0, "end")
            self.user.insert(0, record["username"])
        self.session.configure(values=record["sessions"])
        if record["sessions"]:
            self.session.set(record["session"] or record["sessions"][0])
            self.session.pack(fill="x", after=self.user, pady=4)
        else:
            self.session.set("")
            self.session.pack_forget()

    def enable_login(self):
        user = self.user.get().strip()
        if messagebox.askokcancel("启用自动登录", f"下次启动图形界面时，能接触机器人的人即可进入 {user} 的桌面。",
                                 parent=self.root):
            args = [user] + ([self.session.get()] if self.session.get() else [])
            self.run(lambda: admin("autologin-enable", *args), self.show_login)

    def undo_login(self):
        self.run(lambda: admin("autologin-disable"), self.show_login)

    def show_wallet(self, record):
        self.wallet.set(record["detail"])

    def change_wallet(self, blank):
        if blank and not messagebox.askokcancel(
            "允许免密存储", f"账号 {self.account} 的免密密钥环会明文保存秘密。已有密钥环请在系统窗口输入原密码，再把新密码留空。",
            parent=self.root
        ):
            return
        self.run(lambda: keyring(blank), self.show_wallet)

    def new_grant(self):
        if self.grant:
            self.note.set("请先撤销当前授权。")
            return
        names = simpledialog.askstring("授权客户端", "允许切换开机启动的服务（用空格分隔）",
                                       initialvalue=self.unit.get(), parent=self.root)
        if not names:
            return
        try:
            scope = services.grant_scope(names.split())
            proc = subprocess.Popen([PKEXEC, "--disable-internal-agent", HELPER, "grant", "--", *scope],
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, text=True)
        except (ValueError, OSError) as exc:
            self.note.set(str(exc))
            return
        self.grant = proc
        self.ticket.set("")
        self.grant_note.set("等待管理员授权…")
        self.grant_box.pack(fill="x", pady=4)

        def monitor():
            last_message = ""
            with proc.stdout:
                for line in proc.stdout:
                    value = line.strip()
                    if re.fullmatch(r"[0-9a-f]{64}", value):
                        self.events.put((self.granted, (proc, value)))
                    elif value:
                        last_message = value[:300]
            code = proc.wait()
            self.events.put((self.ended, (proc, last_message if code else "")))
        threading.Thread(target=monitor, daemon=True).start()

    def granted(self, proc, value):
        if self.grant is proc:
            self.ticket.set(value)
            self.grant_note.set("客户端桌面 → Startup units　·　授权码 2 分钟内有效，仅可连接一次。")

    def send_ticket(self):
        if self.ticket.get():
            self.root.clipboard_clear()
            self.root.clipboard_append("simba-unit-grant:" + self.ticket.get())
            self.grant_note.set("在客户端打开 Startup units 并点 Attach。关闭了剪贴板共享时，请手动输入上方授权码。")

    def ended(self, proc, message):
        if self.grant is proc:
            self.revoke()
            self.grant_note.set(message or "授权已结束。")

    def revoke(self):
        if self.grant:
            self.grant.stdin.close()
            self.grant = None
        self.ticket.set("")
        self.grant_box.pack_forget()
        self.grant_note.set("授权已撤销。")

    def close(self):
        self.root.after_cancel(self.timer)
        self.revoke()
        self.root.destroy()


if __name__ == "__main__":
    root = tk.Tk()
    Settings(root)
    root.mainloop()
