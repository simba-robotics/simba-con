import io
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import services


def frame(payload):
    return struct.pack('>I', len(payload)) + payload


def responses(data):
    source = io.BytesIO(data)
    replies = []
    while header := source.read(4):
        size, = struct.unpack('>I', header)
        replies.append(json.loads(source.read(size)))
    return replies


class BootFlags(unittest.TestCase):
    def test_scope_and_names(self):
        self.assertEqual(services.grant_scope(['driver@front.service', 'ros.service', 'ros.service']),
                         ['driver@front.service', 'ros.service'])
        for bad in ('--now', '/tmp/gui.service', 'driver@.service', 'driver*', 'driver.service\n',
                    'a.socket', 'x' * 249 + '.service', True):
            with self.subTest(name=bad), self.assertRaises(ValueError):
                services.grant_scope([bad])
        for count in (0, 25):
            with self.assertRaises(ValueError):
                services.grant_scope([f'test-{i}.service' for i in range(count)])

    @patch.object(services.subprocess, 'run')
    def test_explicit_systemd_missing_state_and_failures(self, run):
        args = ('show', '--property=LoadState', '--value', '--', 'absent.service')
        for rc in (0, 4):
            run.return_value = subprocess.CompletedProcess([], rc, 'not-found\n', '')
            self.assertEqual(services.systemctl(*args, allow_missing=True).strip(), 'not-found')
        for stdout, stderr in (('', ''), ('not-found', 'connection lost'), ('loaded', '')):
            run.return_value = subprocess.CompletedProcess([], 1, stdout, stderr)
            with self.assertRaises(ValueError):
                services.systemctl(*args, allow_missing=True)

    @patch.object(services, 'systemctl')
    def test_uses_canonical_unit_names_and_requires_boot_switch(self, ctl):
        ctl.return_value = 'Id=real.service\nLoadState=loaded\nUnitFileState=enabled\nActiveState=active\n'
        with self.assertRaisesRegex(ValueError, 'real.service'):
            services.inspect('alias.service')
        ctl.return_value = 'Id=real.service\nLoadState=loaded\nUnitFileState=static\nActiveState=active\n'
        with self.assertRaisesRegex(ValueError, 'static'):
            services.set_boot('real.service', False)
        self.assertTrue(all(c.args[0] == 'show' for c in ctl.call_args_list))

    @patch.object(services, 'systemctl')
    def test_also_directive_in_a_dropin_or_continuation_blocks_both_remote_actions(self, ctl):
        name = 'ros.service'
        state = f'Id={name}\nLoadState=loaded\nUnitFileState=enabled\nActiveState=active\n'
        for text in ('[Install]\nAlso=extra.service\n',
                     '# /usr/lib/systemd/system/ros.service\n[Install]\nWantedBy=multi-user.target\n'
                     '# /etc/systemd/system/ros.service.d/other.conf\n[Install]\nAlso=\\\n# comment\n extra@%i.service\n',
                     '[Install]\nAlso = extra.service\nAlso=\n'):
            for enabled in (False, True):
                ctl.reset_mock()
                ctl.side_effect = [state, 'no\n', text]
                with self.assertRaisesRegex(ValueError, 'Also='):
                    services.handle(dict(operation='set_boot', name=name, enabled=enabled), [name])
                self.assertEqual([c.args[0] for c in ctl.call_args_list], ['show', 'show', 'cat'])

    @patch.object(services, 'systemctl')
    def test_stale_systemd_metadata_blocks_mutation(self, ctl):
        ctl.side_effect = ['Id=ros.service\nLoadState=loaded\nUnitFileState=enabled\n', 'yes\n']
        with self.assertRaisesRegex(ValueError, '重新加载'):
            services.set_boot('ros.service', False, remote=True)
        self.assertNotIn(call('disable', '--', 'ros.service'), ctl.call_args_list)

    @patch.object(services, 'systemctl')
    def test_remote_boot_actions_do_not_start_or_stop_jobs(self, ctl):
        name = 'ros.service'
        state = f'Id={name}\nLoadState=loaded\nUnitFileState=enabled\nActiveState=active\n'
        for enabled, verb in ((True, 'enable'), (False, 'disable')):
            ctl.reset_mock()
            ctl.side_effect = [state, 'no\n', '[Install]\n#Also=x\nAlso=\nWantedBy=multi-user.target\n', '', state, state]
            listed = services.handle(dict(operation='set_boot', name=name, enabled=enabled), [name])
            self.assertEqual(listed[0]['active'], 'active')
            self.assertEqual(ctl.call_args_list[3], call(verb, '--', name))

    @patch.object(services, 'systemctl')
    def test_remote_scope_and_operations(self, ctl):
        for req in (dict(operation='set_boot', name='other.service', enabled=True),
                    dict(operation='set_boot', name='ros.service', enabled=1),
                    dict(operation='set_boot', name='ros.service', enabled=False, now=True),
                    dict(operation='list', unit='extra.service'), dict(operation='restart'), []):
            with self.assertRaises(ValueError):
                services.handle(req, ['ros.service'])
        ctl.assert_not_called()

    @patch.object(services, 'inspect')
    def test_maximum_authorized_list_fits_one_frame(self, inspect):
        names = [f'{i:02}' + 'a' * 245 + '.service' for i in range(24)]
        self.assertEqual(len(names[0]), 255)
        inspect.side_effect = lambda name: dict(name=name, boot='disabled', active='inactive')
        sink = io.BytesIO()
        services.serve(io.BytesIO(frame(b'{"operation":"list"}')), sink, names)
        payload = sink.getvalue()
        self.assertLessEqual(len(payload) - 4, 65_536)
        self.assertEqual([row['name'] for row in responses(payload)[0]['Ok']], names)

    @patch.object(services, 'inspect')
    def test_protocol_matches_rust_framing_and_recovers_after_bad_json(self, inspect):
        name = 'drive.service'
        inspect.return_value = dict(name=name, boot='enabled', active='active')
        request = b'{"operation":"list"}'
        source = io.BytesIO(frame(b'not json') + frame(request.ljust(services.MAX_FRAME)))
        sink = io.BytesIO()
        services.serve(source, sink, [name])
        first, second = responses(sink.getvalue())
        self.assertIn('Err', first)
        self.assertEqual(second, {'Ok': [inspect.return_value]})
        for data in (b'\x00\x00', frame(b''), struct.pack('>I', 65_537), struct.pack('>I', 4) + b'x'):
            with self.assertRaises(ValueError):
                services.serve(io.BytesIO(data), io.BytesIO(), [name])


class Registration(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.script = self.root / 'ros driver.sh'
        self.script.write_text('#!/bin/sh\nexit 1\n')
        self.script.chmod(0o755)
        self.unit = self.root / 'simba-task-driver.service'
        self.account = SimpleNamespace(pw_name='robot', pw_uid=1013, pw_gid=1042)
        patches = [patch.object(services, 'UNIT_DIR', self.root),
                   patch.object(services.pwd, 'getpwnam', return_value=self.account),
                   patch.object(services.os, 'getgrouplist', return_value=[1042]),
                   patch.object(services.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)),
                   patch.object(services, 'systemctl', return_value='not-found\n'), patch.object(services, 'set_boot')]
        _, self.nss, _, self.access, self.systemctl, self.set_boot = [p.start() for p in patches]
        for p in patches:
            self.addCleanup(p.stop)

    def register(self):
        return services.register('driver', 'robot', str(self.script))

    def test_ordinary_account_task_and_idempotent_retry(self):
        self.register()
        contents = self.unit.read_text()
        self.assertIn(f'ExecStart="{self.script}"\n', contents)
        self.assertIn('User=robot\n', contents)
        self.assertIn('WantedBy=multi-user.target\n', contents)
        self.assertEqual(self.access.call_args.kwargs['user'], 1013)
        self.assertEqual(self.access.call_args.args[0][0], '/usr/bin/test')
        self.set_boot.assert_called_once_with(self.unit.name, True)
        self.register()
        self.assertEqual(self.unit.read_text(), contents)
        with self.assertRaisesRegex(ValueError, '已存在'):
            services.register('driver', 'robot', '/usr/bin/test')
        self.assertEqual(self.unit.read_text(), contents)

    def test_no_registration_if_account_cannot_execute_or_if_vendor_unit_exists(self):
        self.access.return_value.returncode = 1
        with self.assertRaisesRegex(ValueError, '账号无法'):
            self.register()
        self.access.return_value.returncode = 0
        self.systemctl.return_value = 'loaded\n'
        with self.assertRaisesRegex(ValueError, '已有 unit'):
            self.register()
        self.assertFalse(self.unit.exists())
        self.set_boot.assert_not_called()

    def test_reject_root_path_or_config_injection_and_mismatched_existing_file(self):
        self.account.pw_uid = 0
        with self.assertRaises(ValueError):
            self.register()
        self.account.pw_uid = 1013
        for path in ('ros.sh', '/tmp/ros\nUser=root', '/tmp/%n', '/tmp/"script'):
            with self.assertRaises(ValueError):
                services.register('driver', 'robot', path)
        self.unit.symlink_to(self.script)
        with self.assertRaisesRegex(ValueError, '已存在'):
            self.register()
        self.assertEqual(self.script.read_text(), '#!/bin/sh\nexit 1\n')

    def test_failed_reload_leaves_complete_retryable_unit(self):
        self.systemctl.side_effect = ['not-found\n', ValueError('reload failed')]
        with self.assertRaisesRegex(ValueError, 'reload failed'):
            self.register()
        self.assertTrue(self.unit.read_text().endswith('WantedBy=multi-user.target\n'))
        self.systemctl.side_effect = None
        self.register()
        self.set_boot.assert_called_once_with(self.unit.name, True)


if __name__ == '__main__':
    unittest.main()
