import concurrent.futures
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import autologin as login


class LocalAutologin(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        root_patch = patch.object(login, '_ROOT', self.root)
        root_patch.start()
        self.addCleanup(root_patch.stop)
        self.user = SimpleNamespace(pw_name='robot', pw_uid=1002, pw_gid=1002, pw_shell='/bin/bash')
        lookups = [patch.object(login.pwd, 'getpwnam', return_value=self.user),
                   patch.object(login.os, 'getgrouplist', return_value=[1002]),
                   patch.object(login.grp, 'getgrnam', side_effect=KeyError)]
        self.nss, self.groups, self.group = [p.start() for p in lookups]
        for p in lookups:
            self.addCleanup(p.stop)
        self.file('bin/bash', '#!/bin/sh\n', 0o755)

    def file(self, name, text, mode=0o644):
        p = self.root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text.encode())
        p.chmod(mode)
        return p

    def select(self, manager):
        dm = '/usr/sbin/' + manager
        self.file(dm.lstrip('/'), '#!/bin/sh\n', 0o755)
        self.file('etc/X11/default-display-manager', dm + '\n')
        target = f'/usr/lib/systemd/system/{manager}.service'
        self.file(target.lstrip('/'), '[Service]\nExecStart=' + dm + '\n')
        p = self.root / 'etc/systemd/system/display-manager.service'
        p.parent.mkdir(parents=True, exist_ok=True)
        p.unlink(missing_ok=True)
        p.symlink_to(target)

    def test_gdm_keeps_admin_values_comments_mode_and_exact_newlines(self):
        self.select('gdm3')
        old = '# administrator\r\n[daemon]\r\nAutomaticLoginEnable=false\r\nAutomaticLogin=old\r\nWaylandEnable=false\r\n[debug]\r\nEnable=true'
        path = self.file('etc/gdm3/custom.conf', old, 0o640)
        self.assertEqual(login.status()['state'], 'available')
        self.assertFalse((self.root / login._STATE_DIR).exists())
        self.assertEqual(login.enable('robot')['state'], 'enabled')
        self.assertIn('AutomaticLogin=robot', path.read_text())
        self.assertIn('WaylandEnable=false', path.read_text())
        self.assertEqual(path.stat().st_mode & 0o777, 0o640)
        self.assertEqual(login.enable('robot')['username'], 'robot')
        self.assertEqual(login.disable()['state'], 'available')
        self.assertEqual(path.read_bytes(), old.encode())
        self.assertEqual(login.disable()['state'], 'available')

    def test_active_unmanaged_gdm_and_timed_login_are_preserved(self):
        self.select('gdm')
        for k in ('AutomaticLogin', 'TimedLogin'):
            data = f'[daemon]\n{k}Enable=true\n{k}=someone\n'
            path = self.file('etc/gdm/custom.conf', data)
            self.assertEqual(login.status()['state'], 'unmanaged')
            with self.assertRaises(ValueError):
                login.enable('robot')
            login.disable()
            self.assertEqual(path.read_text(), data)

    def test_lightdm_scopes_to_seat0_and_preserves_other_seats(self):
        self.select('lightdm')
        admin = self.file('etc/lightdm/lightdm.conf', '[Seat:seat1]\nautologin-user=existing\n')
        self.assertEqual(login.enable('robot')['state'], 'enabled')
        target = self.root / login._TARGETS['lightdm'][0]
        self.assertIn('[Seat:seat0]', target.read_text())
        self.assertNotIn('[Seat:*]', target.read_text())
        login.disable()
        self.assertFalse(target.exists())
        self.assertIn('existing', admin.read_text())

    def test_lightdm_wildcard_and_sddm_higher_precedence(self):
        self.select('lightdm')
        self.file('usr/share/lightdm/lightdm.conf.d/50-admin.conf', '[Seat:seat*]\nautologin-user=existing\n')
        self.assertEqual(login.status()['state'], 'unmanaged')
        self.select('sddm')
        self.file('etc/sddm.conf', '[Autologin]\nUser=\n')
        with self.assertRaisesRegex(ValueError, '优先级'):
            login.enable('robot')
        self.assertFalse((self.root / login._TARGETS['sddm'][0]).exists())

    def test_lightdm_merges_default_before_seat_even_if_file_order_differs(self):
        self.select('lightdm')
        self.file('usr/share/lightdm/lightdm.conf.d/10-seat.conf', '[Seat:seat0]\nautologin-user=existing\n')
        self.file('etc/lightdm/lightdm.conf', '[Seat:*]\nautologin-user=\n')
        self.assertEqual(login.status()['username'], 'existing')
        with self.assertRaises(ValueError):
            login.enable('robot')

    def test_lightdm_later_matching_group_can_override_same_seat_block(self):
        self.select('lightdm')
        self.file('usr/share/lightdm/lightdm.conf.d/10-groups.conf',
                  '[Seat:seat0]\ngreeter-session=default\n[Seat:seat?]\nautologin-user=\n')
        with self.assertRaisesRegex(ValueError, '优先级'):
            login.enable('robot')

    def test_sddm_requires_installed_session_and_does_not_relogin(self):
        self.select('sddm')
        self.file('usr/share/xsessions/xfce.desktop', '[Desktop Entry]\n')
        self.file('usr/share/wayland-sessions/plasma.desktop', '[Desktop Entry]\n')
        self.assertEqual(login.status()['sessions'], ['plasma.desktop', 'xfce.desktop'])
        for invalid in (None, '../../wrong.desktop', 'missing.desktop'):
            with self.assertRaisesRegex(ValueError, '桌面会话'):
                login.enable('robot', invalid)
        self.assertEqual(login.enable('robot', 'plasma.desktop')['state'], 'enabled')
        target = self.root / login._TARGETS['sddm'][0]
        self.assertIn('Session=plasma.desktop\nRelogin=false', target.read_text())
        with self.assertRaisesRegex(ValueError, '先撤销'):
            login.enable('robot', 'xfce.desktop')
        self.assertEqual(login.enable('robot')['session'], 'plasma.desktop')
        login.disable()
        self.assertFalse(target.exists())

    def test_unknown_or_conflicting_display_manager(self):
        self.assertEqual(login.status()['state'], 'unavailable')
        self.select('gdm3')
        self.file('etc/gdm3/custom.conf', '')
        self.file('usr/bin/sddm', 'sddm', 0o755)
        self.file('etc/X11/default-display-manager', '/usr/bin/sddm\n')
        with self.assertRaisesRegex(ValueError, '不一致'):
            login.enable('robot')
        (self.root / 'usr/lib/systemd/system/gdm3.service').unlink()
        self.assertEqual(login.status()['state'], 'unavailable')

    def test_conflicting_or_unknown_accounts(self):
        self.select('lightdm')
        for name in (None, True, 'root\n[daemon]', 'robot|', './robot'):
            with self.assertRaises(ValueError):
                login.enable(name)
        self.nss.side_effect = KeyError
        with self.assertRaisesRegex(ValueError, 'NSS'):
            login.enable('robot')
        self.nss.side_effect = None
        for uid, shell in ((0, '/bin/bash'), (999, '/bin/bash'), (65534, '/bin/bash'),
                           (1002, '/bin/false'), (1002, '/no-such-shell')):
            self.user.pw_uid, self.user.pw_shell = uid, shell
            with self.assertRaises(ValueError):
                login.enable('robot')
        self.user.pw_uid, self.user.pw_shell = 1002, '/bin/bash'
        self.group.side_effect = lambda name: SimpleNamespace(gr_gid=27 if name == 'sudo' else 999)
        self.groups.return_value = [1002, 27]
        with self.assertRaisesRegex(ValueError, 'sudo'):
            login.enable('robot')
        self.assertFalse((self.root / login._TARGETS['lightdm'][0]).exists())

    def test_uid_policy_comes_from_login_defs(self):
        self.select('lightdm')
        self.file('etc/login.defs', 'UID_MIN 5000\nUID_MAX 5999\n')
        with self.assertRaises(ValueError):
            login.enable('robot')
        self.user.pw_uid = 5012
        self.assertEqual(login.enable('robot')['state'], 'enabled')

    def test_recovery_after_interrupted_enable_and_disable(self):
        self.select('gdm3')
        dest = self.file('etc/gdm3/custom.conf', '[daemon]\n')
        original = login._replace

        def interrupt_config(path, *args):
            if path == dest:
                raise OSError('power cut')
            return original(path, *args)

        with patch.object(login, '_replace', side_effect=interrupt_config), self.assertRaises(OSError):
            login.enable('robot')
        self.assertEqual(login.status()['state'], 'pending')
        self.assertEqual(login.enable('robot')['state'], 'enabled')

        def interrupt_cleanup(path, *args):
            if path == self.root / login._STATE:
                raise OSError('power cut')
            return original(path, *args)

        with patch.object(login, '_replace', side_effect=interrupt_cleanup), self.assertRaises(OSError):
            login.disable()
        self.assertEqual(login.status()['state'], 'pending')
        self.assertEqual(login.disable()['state'], 'available')
        self.assertFalse((self.root / login._STATE).exists())

    def test_changed_content_not_overwritten_and_other_dm_can_be_restored(self):
        self.select('lightdm')
        self.assertEqual(login.enable('robot')['state'], 'enabled')
        target = self.root / login._TARGETS['lightdm'][0]
        ours = target.read_text()
        target.write_text(ours + '# admin edit\n')
        self.assertEqual(login.status()['state'], 'conflict')
        with self.assertRaisesRegex(ValueError, '其他程序'):
            login.disable()
        self.assertIn('# admin edit', target.read_text())
        target.write_text(ours)
        self.select('gdm3')
        gdm = self.file('etc/gdm3/custom.conf', '[daemon]\n')
        self.assertEqual(login.status()['state'], 'conflict')
        self.assertEqual(login.disable()['state'], 'available')
        self.assertFalse(target.exists())
        self.assertEqual(gdm.read_text(), '[daemon]\n')

    def test_existing_dropin_and_symlinks_are_never_overwritten(self):
        self.select('lightdm')
        target = self.file(login._TARGETS['lightdm'][0], 'admin-file\n')
        with self.assertRaisesRegex(ValueError, '不由本工具'):
            login.enable('robot')
        target.unlink()
        protected = self.file('etc/protected', 'must survive')
        target.symlink_to(protected)
        with self.assertRaisesRegex(ValueError, '符号链接'):
            login.enable('robot')
        self.assertEqual(protected.read_text(), 'must survive')
        self.assertFalse((self.root / login._STATE).exists())

    def test_uid_reuse_or_session_removal_leaves_undo_available(self):
        self.select('sddm')
        session = self.file('usr/share/xsessions/xfce.desktop', '[Desktop Entry]\n')
        self.assertEqual(login.enable('robot')['state'], 'enabled')
        self.user.pw_uid += 1
        self.assertIn('UID', login.status()['message'])
        self.user.pw_uid -= 1
        session.unlink()
        self.assertEqual(login.status()['state'], 'conflict')
        self.assertEqual(login.disable()['state'], 'available')

    def test_external_policy_drift_and_parent_symlink(self):
        self.select('gdm3')
        target = self.file('etc/gdm3/custom.conf', '[daemon]\n')
        self.assertEqual(login.enable('robot')['state'], 'enabled')
        self.file('run/gdm3/custom.conf', '[daemon]\nAutomaticLoginEnable=false\n')
        self.assertEqual(login.status()['state'], 'conflict')
        login.disable()
        self.assertEqual(target.read_text(), '[daemon]\n')
        self.select('lightdm')
        target_dir = self.root / 'etc/lightdm/lightdm.conf.d'
        target_dir.parent.mkdir(parents=True)
        redirect = self.root / 'tmp-controlled-dir'
        redirect.mkdir()
        target_dir.symlink_to(redirect, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, '符号链接'):
            login.enable('robot')
        self.assertEqual(list(redirect.iterdir()), [])

    def test_repeated_concurrent_enable_has_one_original(self):
        self.select('gdm3')
        old = '[daemon]\n# original\n'
        dest = self.file('etc/gdm3/custom.conf', old)
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            self.assertEqual([r['state'] for r in pool.map(login.enable, ['robot'] * 4)], ['enabled'] * 4)
        self.assertEqual(json.loads((self.root / login._STATE).read_text())['before'], old)
        login.disable()
        self.assertEqual(dest.read_text(), old)


if __name__ == '__main__':
    unittest.main()
