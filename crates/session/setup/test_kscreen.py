import contextlib
import io
import unittest
from unittest.mock import patch
import kscreen


def output(identifier, name, active):
    return {"id": identifier, "name": name, "connected": True, "enabled": active, "currentModeId": "1",
            "modes": [{"id":"1", "size":{"width":1920,"height":1080}, "refreshRate":59.94},
                      {"id":"2", "size":{"width":1280,"height":720}, "refreshRate":60}],
            "pos":{"x":0,"y":0}}


class KScreenTest(unittest.TestCase):
    def test_atomic_switch_checks_both_outputs(self):
        src = output(1, "DP-1", True)
        dest = output(2, "Virtual-1", False)
        first = {o["name"]:o for o in (src,dest)}
        last = {"DP-1":dict(src, enabled=False), "Virtual-1":dict(dest, enabled=True, currentModeId="2")}
        with patch.object(kscreen, "outputs", side_effect=[first,last]), patch.object(kscreen, "doctor") as apply:
            with contextlib.redirect_stdout(io.StringIO()):
                kscreen.change(["switch", "DP-1", "Virtual-1", "1280x720"])
            apply.assert_called_once_with("output.2.enable","output.2.mode.2","output.2.position.0,0","output.1.disable")

    def test_source_unplugged_during_switch_leaves_destination_on(self):
        src = output(1, "DP-1", True)
        dest = output(2, "Virtual-1", False)
        first = {o["name"]:o for o in (src,dest)}
        last = {"Virtual-1":dict(dest, enabled=True)}
        with patch.object(kscreen, "outputs", side_effect=[first]+[last]*12), patch.object(kscreen, "doctor") as apply, patch.object(kscreen.time, "sleep"):
            with self.assertRaises(KeyError):
                kscreen.change(["switch", "DP-1", "Virtual-1", "1280x720"])
            self.assertEqual(apply.call_count, 1)
