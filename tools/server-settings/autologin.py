"""Configure the selected local display manager without restarting it.

GDM uses [daemon] in the distro's custom.conf (GNOME system-admin-guide,
login-automatic). SDDM uses [Autologin] (sddm.conf(5)). LightDM reads local
conf.d before its main file and applies [Seat:seat0] to the local seat.
Only the helper calls enable/disable; status never creates or repairs files.
"""
import configparser
import contextlib
import fcntl
import grp
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import shutil
import stat
import tempfile

_ROOT = Path('/')
_STATE_DIR = 'var/lib/simba-server-settings/autologin'
_STATE = _STATE_DIR + '/state.json'
_TARGETS = {
    'gdm': ('etc/gdm3/custom.conf', 'etc/gdm/custom.conf', 'etc/gdm3/daemon.conf'),
    'lightdm': ('etc/lightdm/lightdm.conf.d/90-simba-autologin.conf',),
    'sddm': ('etc/sddm.conf.d/90-simba-autologin.conf',),
}
_SECTION = {'gdm': 'daemon', 'sddm': 'Autologin', 'lightdm': 'Seat:seat0'}


def _read(path):
    try:
        return path.read_bytes().decode('utf-8')
    except FileNotFoundError:
        return None


def _selected():
    names = {'gdm': 'gdm', 'gdm3': 'gdm', 'sddm': 'sddm', 'lightdm': 'lightdm'}
    choices = []
    unit = _ROOT / 'etc/systemd/system/display-manager.service'
    if unit.is_symlink():
        link = unit.readlink()
        target = Path(os.path.normpath(link if link.is_absolute() else Path('/etc/systemd/system') / link))
        name = target.name
        unit_dirs = ('/lib/systemd/system', '/usr/lib/systemd/system', '/etc/systemd/system')
        if (str(target.parent) not in unit_dirs or not (_ROOT / str(target).lstrip('/')).is_file()
                or not name.endswith('.service') or name[:-8] not in names):
            raise ValueError('系统已屏蔽显示管理器或选用了不支持的服务。')
        choices.append(names[name[:-8]])
    elif unit.exists():
        raise ValueError('display-manager.service 是自定义单元，无法确认显示管理器。')
    default = _read(_ROOT / 'etc/X11/default-display-manager')
    if default is not None:
        selected = Path(default.strip())
        name = selected.name
        executable = _ROOT / str(selected).lstrip('/')
        if (str(selected.parent) not in ('/usr/sbin', '/usr/bin', '/sbin', '/bin') or name not in names
                or not executable.is_file() or not os.access(executable, os.X_OK)):
            raise ValueError('默认显示管理器不属于 GDM、SDDM 或 LightDM。')
        choices.append(names[name])
    if len(set(choices)) != 1:
        raise ValueError('未选定显示管理器，或 systemd 和 X11 的选择不一致。')
    return choices[0]


def _destination(manager):
    candidates = _TARGETS[manager]
    if manager != 'gdm':
        return candidates[0]
    found = [name for name in candidates if (_ROOT / name).exists()]
    if len(found) != 1:
        raise ValueError('无法唯一确定 GDM 的主配置文件，请检查发行版的 GDM 配置。')
    return found[0]


def _account(username):
    if not isinstance(username, str) or not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_.@-]{0,127}', username):
        raise ValueError('请输入普通系统账号的登录名。')
    try:
        user = pwd.getpwnam(username)
    except KeyError:
        raise ValueError('NSS 找不到这个账号。') from None
    bounds = {'UID_MIN': 1000, 'UID_MAX': 60000}
    for line in (_read(_ROOT / 'etc/login.defs') or '').splitlines():
        fields = line.split('#', 1)[0].split()
        if fields and fields[0] in bounds:
            if len(fields) != 2 or not fields[1].isdigit():
                raise ValueError('无法读取 login.defs 中的普通账号 UID 范围。')
            bounds[fields[0]] = int(fields[1])
    if (user.pw_name != username or user.pw_uid in (0, 65534) or user.pw_gid == 0
            or not bounds['UID_MIN'] <= user.pw_uid <= bounds['UID_MAX']
            or not user.pw_shell.startswith('/') or Path(user.pw_shell).name in ('false', 'nologin', 'true')):
        raise ValueError('请选择可登录的普通账号，系统服务账号不能自动登录。')
    shell = _ROOT / user.pw_shell.lstrip('/')
    if not shell.is_file() or not os.access(shell, os.X_OK):
        raise ValueError('账号的登录 shell 不存在或不可执行。')
    groups = set(os.getgrouplist(username, user.pw_gid))
    for name in ('sudo', 'wheel', 'admin', 'root', 'docker', 'lxd', 'disk'):
        try:
            gid = grp.getgrnam(name).gr_gid
        except KeyError:
            continue
        if gid in groups:
            raise ValueError(f'请使用专用普通账号。该账号属于特权组 {name}。')
    return user.pw_uid


def _sections(path):
    parser = configparser.ConfigParser(interpolation=None, delimiters=('=',), strict=False,
                                       default_section='__simba_unused__', empty_lines_in_values=False)
    parser.optionxform = str
    try:
        parser.read_string(_read(path) or '')
    except configparser.Error as error:
        raise ValueError(f'无法解析显示管理器配置 {path}。') from error
    return parser


def _config(manager, dest):
    """Inspect external policies before installing our highest applicable values."""
    if manager == 'gdm':
        config = _sections(_ROOT / dest)
        options = dict(config.items('daemon')) if config.has_section('daemon') else {}
        for name in ('run/gdm/custom.conf', 'run/gdm3/custom.conf'):
            runtime = _sections(_ROOT / name)
            if runtime.has_section('daemon') and any(k in runtime['daemon'] for k in (
                    'AutomaticLogin', 'AutomaticLoginEnable', 'TimedLoginEnable')):
                raise ValueError(f'运行时配置 /{name} 设置了登录策略，请先核对。')
        return options

    if manager == 'sddm':
        dirs = ('usr/lib/sddm/sddm.conf.d', 'etc/sddm.conf.d')
        main = 'etc/sddm.conf'
        keys = {'User', 'Session', 'Relogin'}
    else:
        dirs = ('usr/share/lightdm/lightdm.conf.d', 'etc/lightdm/lightdm.conf.d')
        main = 'etc/lightdm/lightdm.conf'
        keys = {'autologin-user', 'autologin-user-timeout', 'autologin-guest', 'autologin-in-background'}
    # LightDM merges files by section, then applies [Seat:*] followed by the
    # matching seat globs in first-seen order. A later file with a wildcard
    # does not necessarily override an earlier, more specific seat section.
    groups = {'Seat:*': {}} if manager == 'lightdm' else {}
    writers = {name: {} for name in groups}
    destination = _ROOT / dest
    files = []
    for folder in dirs:
        paths = set((_ROOT / folder).glob('*.conf'))
        if _ROOT / folder == destination.parent:
            paths.add(destination)
        files.extend(sorted(paths))
    for path in [*files, _ROOT / main]:
        if path == destination:
            section = _SECTION[manager]
            groups.setdefault(section, {})
            writers.setdefault(section, {}).update(dict.fromkeys(keys, path))
            continue
        cfg = _sections(path)
        if manager == 'sddm' and any(
            cfg.has_option(group, 'SessionDir') and cfg[group]['SessionDir'].rstrip('/') != standard
            for group, standard in (('X11', '/usr/share/xsessions'), ('Wayland', '/usr/share/wayland-sessions'))
        ):
            raise ValueError(f'{path} 自定义了 SessionDir。请在 SDDM 配置中管理该桌面的自动登录。')
        for group in cfg.sections():
            section = 'Seat:*' if manager == 'lightdm' and group == 'SeatDefaults' else group
            if manager == 'lightdm':
                # GPatternSpec uses only * and ?, unlike shell character classes.
                glob = re.escape(section[5:]).replace(r'\*', '.*').replace(r'\?', '.')
                if not section.startswith('Seat:') or not re.fullmatch(glob, 'seat0'):
                    continue
            elif section != _SECTION[manager]:
                continue
            values = dict(cfg.items(group))
            groups.setdefault(section, {}).update(values)
            writers.setdefault(section, {}).update(dict.fromkeys(values.keys() & keys, path))
    values, origins = {}, {}
    for section in groups:
        values.update(groups[section])
        origins.update(writers[section])
    for path in origins.values():
        if path != destination:
            raise ValueError(f'/{path.relative_to(_ROOT)} 含有优先级更高的登录配置，请先核对。')
    if manager == 'lightdm' and values.get('type', 'local') != 'local':
        raise ValueError('seat0 使用了非本地会话类型。')
    return values


def _external(manager, values):
    on = ('true', 'yes', '1', 'on')
    if manager == 'gdm':
        if values.get('TimedLoginEnable', '').lower() in on:
            return values.get('TimedLogin') or '（定时登录）'
        if values.get('AutomaticLoginEnable', '').lower() in on:
            return values.get('AutomaticLogin') or '（已启用）'
        return ''
    if manager == 'lightdm':
        return values.get('autologin-user') or ('（访客）' if values.get('autologin-guest', '').lower() in on else '')
    return values.get('User', '')


def _sessions():
    return sorted({p.name for d in ('usr/share/xsessions', 'usr/share/wayland-sessions')
                   for p in (_ROOT / d).glob('*.desktop') if p.is_file()
                   and re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.+-]*\.desktop', p.name)})


def _content(manager, previous, username, session):
    if manager == 'lightdm':
        return (f'[Seat:seat0]\nautologin-user={username}\nautologin-user-timeout=0\n'
                'autologin-guest=false\nautologin-in-background=false\n')
    if manager == 'sddm':
        return f'[Autologin]\nUser={username}\nSession={session}\nRelogin=false\n'
    # Keep comments, unrelated keys, line endings and all other sections intact.
    lines = previous.splitlines(keepends=True)
    headers = [(i, line.strip()) for i, line in enumerate(lines) if line.strip().startswith('[')]
    starts = [i for i, name in headers if name == '[daemon]']
    if len(starts) > 1:
        raise ValueError('GDM 存在重复的 [daemon] 节，请先合并。')
    nl = '\r\n' if '\r\n' in previous else '\n'
    if not starts:
        return previous + (nl if previous and not previous.endswith('\n') else '') + (
            f'[daemon]{nl}AutomaticLoginEnable=True{nl}AutomaticLogin={username}{nl}')
    start = starts[0]
    end = next((i for i, _ in headers if i > start), len(lines))
    old = [line for line in lines[start + 1:end] if not re.match(r'^\s*(AutomaticLoginEnable|AutomaticLogin)\s*=', line)]
    return ''.join(lines[:start]) + f'[daemon]{nl}AutomaticLoginEnable=True{nl}AutomaticLogin={username}{nl}' + ''.join(old + lines[end:])


def _secure(path, directory=False):
    st = path.lstat()
    if (not (stat.S_ISDIR(st.st_mode) if directory else stat.S_ISREG(st.st_mode))
            or st.st_uid != _ROOT.stat().st_uid or st.st_mode & 0o022):
        raise ValueError(f'拒绝使用符号链接、非系统所有或可被其他用户修改的路径 {path}。')
    return st


def _parents(path, create=False):
    here = _ROOT
    for part in path.parent.relative_to(_ROOT).parts:
        here = here / part
        if create and not here.exists():
            here.mkdir(mode=0o700 if here == _ROOT / _STATE_DIR else 0o755, exist_ok=True)
        _secure(here, directory=True)


def _durable(path):
    fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _checked(path):
    try:
        _parents(path)
        _secure(path)
    except FileNotFoundError:
        return None
    return _read(path)


def _replace(path, old, new, mode):
    _parents(path, create=True)
    if _checked(path) != old:
        raise ValueError(f'{path} 已被其他程序修改，未覆盖。')
    if new is None:
        if old is not None:
            path.unlink()
            _durable(path)
        return
    fd, tmp = tempfile.mkstemp(prefix='.simba-', dir=path.parent)
    try:
        with os.fdopen(fd, 'wb') as out:
            out.write(new.encode('utf-8'))
            out.flush()
            if old is not None:
                st = _secure(path)
                os.fchown(out.fileno(), st.st_uid, st.st_gid)
                shutil.copystat(path, tmp, follow_symlinks=False)
            else:
                os.fchmod(out.fileno(), mode)
            os.fsync(out.fileno())
        if _checked(path) != old:
            raise ValueError(f'{path} 已被其他程序修改，未覆盖。')
        if old is None:
            os.link(tmp, path)  # No replacement if an administrator created the file.
        else:
            os.replace(tmp, path)
        _durable(path)
    finally:
        Path(tmp).unlink(missing_ok=True)


@contextlib.contextmanager
def _lock():
    path = _ROOT / _STATE_DIR / 'lock'
    _parents(path, create=True)
    fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        _secure(path)
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def _record():
    raw = _checked(_ROOT / _STATE)
    if raw is None:
        return None
    try:
        rec = json.loads(raw)
        if (rec['path'] not in _TARGETS[rec['manager']] or not isinstance(rec['username'], str)
                or type(rec['uid']) is not int or not isinstance(rec['session'], str)
                or not re.fullmatch('[0-9a-f]{64}', rec['after'])
                or rec['before'] is not None and not isinstance(rec['before'], str)):
            raise ValueError
        return rec
    except (KeyError, TypeError, ValueError):
        raise ValueError('自动登录的恢复记录不完整，请先由管理员核对。') from None


def _hash(text):
    return hashlib.sha256(text.encode('utf-8')).hexdigest() if text is not None else None


def status():
    """Report boot configuration, without reading credentials or applying changes."""
    result = dict(manager='', state='unavailable', username='', session='', sessions=[], message='')
    try:
        rec = _record()
        if rec:
            result.update(manager=rec['manager'], username=rec['username'], session=rec['session'], state='conflict')
        manager = _selected()
        if rec and manager != rec['manager']:
            raise ValueError('默认显示管理器已改变。可撤销原管理器中由 Simba 写入的配置。')
        result.update(manager=manager, sessions=_sessions() if manager == 'sddm' else [])
        dest = _destination(manager)
        if rec and dest != rec['path']:
            raise ValueError('显示管理器的配置路径已改变，请先核对原配置。')
        current = _checked(_ROOT / dest)
        if rec:
            if current == rec['before']:
                result.update(state='pending', message='上次操作被中断，可重新启用或撤销。')
            elif _hash(current) != rec['after']:
                raise ValueError('管理员已修改登录配置。请核对后再撤销，原文件将保留。')
            else:
                if _account(rec['username']) != rec['uid']:
                    raise ValueError('自动登录账号的 UID 已改变。请核对后重新配置。')
                if manager == 'sddm' and rec['session'] not in result['sessions']:
                    raise ValueError('原来选定的 SDDM 桌面会话已被移除，请重新配置。')
                settings = _config(manager, dest)
                if manager == 'gdm' and _external(manager, settings) != rec['username']:
                    raise ValueError('GDM 配置未指向选定账号，请核对。')
                if manager != 'gdm' and _external(manager, settings):
                    raise ValueError('其他配置也启用了自动登录，请核对优先级。')
                result.update(state='enabled', message='下次启动图形登录服务时生效。')
            return result
        if manager != 'gdm' and current is not None:
            raise ValueError(f'/{dest} 已存在且不由本工具管理。')
        external = _external(manager, _config(manager, dest))
        if external:
            result.update(state='unmanaged', username=external, message='自动登录已由管理员配置。')
        else:
            result.update(state='available', message='可为专用普通账号配置本地自动登录。')
    except PermissionError:
        result['message'] = '读取这台机器的自动登录配置需要管理员权限，请点「读取管理员状态」。'
    except (ValueError, OSError) as error:
        result['message'] = str(error)
    return result


def enable(username, session=None):
    uid = _account(username)
    with _lock():
        info = status()
        if info['state'] not in ('available', 'pending', 'enabled'):
            raise ValueError(info['message'])
        manager = info['manager']
        if manager == 'sddm':
            installed = info['sessions']
            session = session or info['session'] or (installed[0] if len(installed) == 1 else None)
            if session not in installed:
                raise ValueError('SDDM 需要选择一个已安装的桌面会话。')
        elif session:
            raise ValueError('仅 SDDM 需要指定桌面会话。')
        else:
            session = ''
        rec = _record()
        if rec and (username, uid, session) != (rec['username'], rec['uid'], rec['session']):
            raise ValueError('请先撤销原账号的配置，再选择新账号或桌面。')
        if info['state'] == 'enabled':
            return info
        dest = _destination(manager)
        path = _ROOT / dest
        before = _checked(path)
        if manager != 'gdm' and before is not None or rec and before != rec['before']:
            raise ValueError('登录配置已改变，未覆盖。')
        if manager == 'gdm' and before is None:
            raise ValueError('GDM 主配置文件已消失。')
        if manager != _selected() or _external(manager, _config(manager, dest)):
            raise ValueError('显示管理器或登录配置已改变，请重新核对。')
        after = _content(manager, before, username, session)
        if rec:
            if _hash(after) != rec['after']:
                raise ValueError('待恢复的配置与之前的写入记录不一致。')
        else:
            rec = dict(manager=manager, path=dest, username=username, uid=uid, session=session, before=before, after=_hash(after))
            _replace(_ROOT / _STATE, None, json.dumps(rec), 0o600)
        _replace(path, before, after, 0o644)
        return status()


def disable():
    with _lock():
        raw = _checked(_ROOT / _STATE)
        rec = _record()
        if rec:
            path = _ROOT / rec['path']
            current = _checked(path)
            if current != rec['before']:
                if _hash(current) != rec['after']:
                    raise ValueError('登录配置已被其他程序修改。请核对后再撤销，文件未被改写。')
                _replace(path, current, rec['before'], 0o644)
            _replace(_ROOT / _STATE, raw, None, 0o600)
        return status()
