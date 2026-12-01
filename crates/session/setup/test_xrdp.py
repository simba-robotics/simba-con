import unittest
from xrdp import profiles

XRDP = """[Globals]
port=3389
certificate=/etc/xrdp/cert.pem
[Logging]
LogLevel=INFO
[Xorg]
lib=libxup.so
param=keep
[vnc-any]
ip=ask
port=ask
"""
SESMAN = """[Globals]
ListenAddress=0.0.0.0
ListenPort=3350
[Security]
AllowRootLogin=true
[Sessions]
KillDisconnected=true
[Xorg]
param=/usr/lib/xorg/Xorg
param=-config
param=xrdp/xorg.conf
"""


class ConfigurationTest(unittest.TestCase):
    def test_restrict_and_keep_distro_options(self):
        xrdp, sesman = profiles(XRDP, SESMAN)
        self.assertIn("port=tcp://127.0.0.1:3389", xrdp)
        self.assertNotIn("vnc-any", xrdp)
        self.assertIn("certificate=/etc/xrdp/cert.pem", xrdp)
        self.assertIn("ListenAddress=127.0.0.1", sesman)
        self.assertIn("KillDisconnected=false", sesman)
        self.assertIn("param=-config\nparam=xrdp/xorg.conf", sesman)
        self.assertEqual(profiles(xrdp, sesman), (xrdp, sesman))

    def test_plasma_entrypoint_runs_under_sesman(self):
        _, sesman = profiles(XRDP, SESMAN, "/usr/bin/startplasma-x11")
        self.assertIn("EnableUserWindowManager=false", sesman)
        self.assertIn("DefaultWindowManager=/usr/bin/startplasma-x11", sesman)

    def test_socket_sesman_and_reject_incomplete_configs(self):
        _, new = profiles(XRDP, SESMAN.replace("ListenAddress=0.0.0.0\nListenPort=3350","ListenPort=sesman.socket"))
        self.assertIn("ListenPort=sesman.socket", new)
        self.assertNotIn("ListenAddress=", new)
        with self.assertRaises(ValueError):
            profiles(XRDP.replace("[Xorg]", "[Xvnc]"), SESMAN)


if __name__ == "__main__":
    unittest.main()
