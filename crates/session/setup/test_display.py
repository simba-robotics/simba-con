import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from evdi import edid_for
from mutter import provision


class TestDisplays(unittest.TestCase):
    def test_preset_edids(self):
        for size, clock in [("1280x720", 7425), ("1920x1080", 14850)]:
            with self.subTest(size=size):
                data = edid_for(size)
                self.assertEqual((len(data), sum(data) % 256), (128, 0))
                self.assertEqual(int.from_bytes(data[54:56], "little"), clock)
        with self.assertRaises(ValueError):
            edid_for("0x0")

    def test_provision_preserves_distro_shell_command(self):
        def output(args, **kwargs):
            if "list-units" in args:
                return "org.gnome.Shell@user.service loaded active running GNOME Shell"
            if "--help" in args:
                return "--virtual-monitor"
            return "# /usr/lib/systemd/user/org.gnome.Shell@.service\n[Service]\nExecStart=/usr/bin/gnome-shell --mode=%i\n"
        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, {"XDG_CONFIG_HOME": root}), \
                patch.object(subprocess, "check_output", side_effect=output), patch.object(subprocess, "run"):
            provision(["1920x1080"])
            path, = Path(root).rglob("*.conf")
            self.assertIn("ExecStart=/usr/bin/gnome-shell --mode=%i --virtual-monitor=1920x1080", path.read_text())
            provision([], remove=True)
            self.assertFalse(path.exists())


if __name__ == "__main__":
    unittest.main()
