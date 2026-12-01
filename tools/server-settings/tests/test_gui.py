"""Exercise the settings window on an X11 test display with isolated backends."""
import os
from pathlib import Path
import sys
import time
import unittest
from unittest.mock import Mock, patch

try:
    import tkinter as tk
except ImportError:
    tk = None


@unittest.skipUnless(tk and os.environ.get("DISPLAY"), "requires Tk and an X11 display")
class SettingsWindow(unittest.TestCase):
    def setUp(self):
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        self.addCleanup(sys.path.pop, 0)
        import gui
        self.gui = gui
        self.root = tk.Tk()
        self.unit = {"name": "driver.service", "boot": "disabled", "active": "active"}
        self.login = {"manager": "sddm", "sessions": ["plasma", "xfce"], "session": "plasma",
                      "username": "", "message": "选择桌面"}
        self.isolate(gui.services, "inspect", return_value=self.unit)
        self.isolate(gui.autologin, "status", return_value=self.login)
        self.admin = self.isolate(gui, "admin", return_value=self.unit)
        self.wallet = self.isolate(gui, "keyring", return_value={"detail": "模拟密钥环"})
        self.settings = gui.Settings(self.root)
        self.addCleanup(self.settings.close)
        self.drain()

    def isolate(self, obj, name, **options):
        patched = patch.object(obj, name, **options)
        self.addCleanup(patched.stop)
        return patched.start()

    def drain(self):
        deadline = time.monotonic() + 2
        while self.settings.busy and time.monotonic() < deadline:
            self.root.update()
            time.sleep(.005)
        self.assertFalse(self.settings.busy)
        self.root.update()

    def test_boot_state_and_selected_account_are_passed_to_helper(self):
        self.assertIn("运行中", self.settings.boot.get())
        self.settings.change_boot(False)
        self.drain()
        self.admin.assert_called_once_with("disable", "driver.service")
        self.settings.tabs.select(1)
        self.root.update()
        self.drain()
        self.assertTrue(self.settings.session.winfo_ismapped())
        self.settings.session.set("xfce")
        self.isolate(self.gui.messagebox, "askokcancel", return_value=True)
        self.admin.return_value = self.login
        self.settings.enable_login()
        self.drain()
        self.admin.assert_called_with("autologin-enable", self.settings.account, "xfce")

    def test_cancel_keeps_keyring_unchanged(self):
        self.settings.tabs.select(2)
        self.root.update()
        self.drain()
        self.isolate(self.gui.messagebox, "askokcancel", return_value=False)
        self.settings.change_wallet(True)
        self.wallet.assert_called_once_with()

    def test_explicit_clipboard_handoff_contains_only_scoped_invitation(self):
        self.settings.ticket.set("ab" * 32)
        self.settings.send_ticket()
        self.assertEqual(self.root.clipboard_get(), "simba-unit-grant:" + "ab" * 32)

    def test_revocation_closes_pipe_and_discards_late_grant(self):
        proc = Mock()
        self.settings.grant = proc
        self.settings.granted(proc, "a" * 64)
        self.assertEqual(self.settings.ticket.get(), "a" * 64)
        self.settings.revoke()
        proc.stdin.close.assert_called_once_with()
        self.settings.granted(proc, "a" * 64)
        self.assertEqual(self.settings.ticket.get(), "")
