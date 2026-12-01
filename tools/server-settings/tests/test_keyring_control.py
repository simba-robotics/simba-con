import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

MODULE_DIR = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(MODULE_DIR))
import keyring_control as keyring


class KeyringTests(unittest.TestCase):
    def test_root_never_contacts_another_accounts_session(self):
        with patch.object(os, "getuid", return_value=0), patch.object(keyring, "_provider") as provider:
            self.assertEqual(keyring.configure(True)["mode"], "unavailable")
            provider.assert_not_called()

    def test_unknown_format_and_symlink_are_untouched(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(keyring.GLib, "get_user_data_dir", return_value=tmp):
            folder = Path(tmp, "keyrings")
            folder.mkdir()
            other = folder / "other.keyring"
            other.write_bytes(b"[keyring]\nprivate fixture")
            login = folder / "login.keyring"
            login.symlink_to(other)
            self.assertEqual(keyring._gnome_mode(), "unknown")
            login.unlink()
            login.write_bytes(b"unknown-format")
            before = keyring._result("gnome", "unknown", "format")
            with patch.object(keyring, "_gnome_status", return_value=before), patch.object(keyring, "_call") as call:
                self.assertEqual(keyring._gnome_configure(None, "service", "passwordless"), before)
                call.assert_not_called()
            self.assertEqual(other.read_bytes(), b"[keyring]\nprivate fixture")

    def test_native_dialog_cancel_and_wrong_password_choice_do_not_report_success(self):
        protected = keyring._result("gnome", "protected", "protected")
        for completed in (False, True):
            with self.subTest(completed=completed), patch.object(keyring, "_gnome_status", side_effect=[protected, protected.copy()]), \
                    patch.object(keyring, "_call", return_value=("/test/prompt",)) as call, \
                    patch.object(keyring, "_show_prompt", return_value=completed):
                result = keyring._gnome_configure(None, ":1.9", "passwordless")
                self.assertEqual(result["mode"], "protected")
                self.assertIn("尚未" if completed else "未完成", result["detail"])
                call.assert_called_once_with(None, ":1.9", keyring.ROOT, keyring.INTERNAL,
                                             "ChangeWithPrompt", "(o)", (keyring.LOGIN,))

    def test_kwallet_uses_concrete_local_wallet_and_does_not_claim_verified_state(self):
        with patch.object(keyring, "_call", side_effect=[("Local",), (["Local", "Other"],), ()]) as call:
            result = keyring._kwallet(None, "org.kde.kwalletd5", True)
            self.assertEqual(result["mode"], "manual")
            self.assertEqual(call.call_args.args[3:7],
                             ("org.kde.KWallet", "changePassword", "(sxs)", ("Local", 0, "Simba Connect")))

    @unittest.skipUnless(all(shutil.which(tool) for tool in ("dbus-run-session", "gnome-keyring-daemon", "secret-tool"))
                         and os.getuid() != 0, "requires a non-root user and GNOME Keyring test tools")
    def test_fresh_login_keyring_survives_a_new_headless_session(self):
        # Each command gets a fresh private bus, runtime directory and daemon.
        # Keep only the temporary account's data directory between sessions.
        with tempfile.TemporaryDirectory() as tmp:
            for phase in ("create", "reopen"):
                runtime = Path(tmp, phase)
                runtime.mkdir(mode=0o700)
                env = {
                    "PATH": os.environ["PATH"], "HOME": tmp, "XDG_DATA_HOME": tmp + "/data",
                    "XDG_CONFIG_HOME": tmp + "/config", "XDG_CACHE_HOME": tmp + "/cache",
                    "XDG_RUNTIME_DIR": str(runtime), "XDG_CURRENT_DESKTOP": "GNOME",
                    "GSETTINGS_BACKEND": "memory", "PYTHONDONTWRITEBYTECODE": "1",
                }
                subprocess.run(["dbus-run-session", "--", sys.executable, __file__, "--fixture", phase],
                               env=env, check=True, timeout=20)


def fixture(phase):
    if phase == "create":
        assert keyring.status()["mode"] == "missing"
        from concurrent.futures import ThreadPoolExecutor
        with ThreadPoolExecutor(max_workers=3) as workers:
            statuses = list(workers.map(keyring.configure, [True] * 3))
        assert all(result["mode"] == "passwordless" for result in statuses)
        keyrings = Path(os.environ["XDG_DATA_HOME"]) / "keyrings"
        assert sorted(path.name for path in keyrings.glob("*.keyring")) == ["login.keyring"]
        subprocess.run(["secret-tool", "store", "--collection=" + keyring.LOGIN, "--label=Fixture",
                        "simba-test", "keyring"], input=b"synthetic sentinel", check=True)
    else:
        assert keyring.status()["mode"] == "passwordless"
        assert subprocess.check_output(["secret-tool", "lookup", "simba-test", "keyring"]).strip() == b"synthetic sentinel"


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--fixture":
        fixture(sys.argv[2])
    else:
        unittest.main()
