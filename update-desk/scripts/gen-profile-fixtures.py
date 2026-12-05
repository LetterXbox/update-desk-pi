#!/usr/bin/env python3
"""Generate the `debian13-stock` profile's fixtures from a VM-0 capture.

Usage: scripts/gen-profile-fixtures.py <capture-dir>

<capture-dir> holds the read-only baseline capture (PLAN Task 28b Part 2,
VM-0): `cloud/` and `netinst-with-sudo/` (each with `capture/` and
`probes/`), and the supplementary captures `supp1/` and `supp2/`. The script reads only
those published trees (never a `private/` directory) and rewrites
`crates/ud-root-proto/fixtures/debian13-stock/`, beside this script's
repository. It needs nothing but Python 3.

The fixture form (coordinator's ruling 2, corrected by review P307-C7): a
configuration file keeps its lines **byte for byte**, dropping only the
lines its consumer itself treats as blank or as comments; exact lines are
kept where the consumer's output is the evidence. The capture's synthetic
product names are templated (`@PI@`, `@CONTROL@` and the control account's
UID, home and session); no other account name, host name or address is
written, and the script refuses to write a file holding one."""
import hashlib
import os
import re
import sys

if len(sys.argv) != 2:
    sys.exit(__doc__)
CAP = os.path.abspath(sys.argv[1])
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..',
                   'crates', 'ud-root-proto', 'fixtures', 'debian13-stock')
FAM = {'cloud': 'cloud', 'netinst': 'netinst-with-sudo'}
SUPP = {'cloud': 'cloud', 'netinst': 'netinst'}
BASE = {
    'cloud': 'the generic cloud image, build 20261015, after its first cloud-init boot',
    'netinst': 'the Debian 13.7 netinst ISO (standard and SSH server tasks), with the sudo prerequisite',
    'both': 'both baselines',
}
VERS = {
    'pam': 'libpam0g, libpam-modules, libpam-modules-bin, libpam-runtime 1.7.0-5; libpam-systemd 257.13-1~deb13u1',
    'nss': 'libnss-systemd 257.13-1~deb13u1 on netinst only',
    'ssh': 'openssh-server 1:10.0p1-7+deb13u4 (its binary reports OpenSSH_10.0p2 Debian-7+deb13u4)',
    'systemd': 'systemd 257.13-1~deb13u1',
    'polkit': 'polkitd 126-2 on cloud only; dbus 1.16.2-2',
    'product': "the product's own files",
}
# The capture's control account in the supplementary session capture.
SUPP_CONTROL_UID = '1001'


def read(path):
    with open(path, encoding='utf-8') as f:
        return f.read()


def capf(fam, rel):
    return read(os.path.join(CAP, FAM[fam], rel))


def supp(fam, rel):
    return read(os.path.join(CAP, 'supp1', SUPP[fam], rel))


def supp2(fam, rel):
    return read(os.path.join(CAP, 'supp2', fam, rel))


def owners(fam):
    """dpkg -S per path: the owning package, or None."""
    d = 'netinst-with-sudo' if fam == 'netinst' else 'cloud'
    out = {}
    for line in read(os.path.join(CAP, 'supp1', d, 'supp1-dpkg-S', 'dpkg-S.tsv')).splitlines():
        f = line.split('\t')
        if len(f) < 4:
            continue
        m = re.match(r'([^:\s]+)(?::\w+)?: ' + re.escape(f[2]) + r'\s*$', f[3])
        out[f[2]] = m.group(1) if m else None
    return out


def canonical(text):
    """The consumers' parsers are not ours: only printable ASCII, TAB and LF."""
    return all(c in '\t\n' or 0x20 <= ord(c) <= 0x7e for c in text)


def blank(s):
    return s.strip(' \t') == ''


def kept(form, text):
    assert canonical(text), 'non-canonical source text'
    out = []
    for l in text.split('\n'):
        s = l.lstrip(' \t')
        if blank(l):
            continue
        if form == 'hash' and s.startswith('#'):
            continue
        if form == 'unit' and (s.startswith('#') or s.startswith(';')):
            continue
        if form == 'js' and (s.startswith('//') or (len(s.rstrip(' \t')) >= 4 and s.startswith('/*')
                                                    and s.rstrip(' \t')[2:].find('*/') == len(s.rstrip(' \t')) - 4)):
            continue
        assert not (form in ('hash', 'unit') and l.rstrip(' \t').endswith('\\')), 'a continuation'
        out.append(l)
    return out


class Doc:
    def __init__(self, fam, area, what):
        self.fam = fam
        self.own = owners(fam) if fam in FAM else {}
        self.lines = [
            '## Update Desk Pi: profile debian13-stock 1, family %s: %s.' % (fam, what),
            '## Synthetic fixture from VM-0 (2026-11-16): %s.' % BASE[fam],
            '## Packages: %s.' % VERS[area],
            '## Made by scripts/gen-profile-fixtures.py. Format: `### file <form> <path>` the',
            "## file's lines byte for byte, without those its consumer reads as blank or comment;",
            '## `### listing <dir>` names; `### absent <path>`; `### lines <key>` exact lines.',
            "## @PI@, @CONTROL@, @CONTROL_UID@, @CONTROL_HOME@ and @SESSION@ stand for the host's values.",
        ]

    def note(self, s):
        self.lines.append('## ' + s)

    def file(self, form, path, text):
        pkg = self.own.get(path)
        self.note('%s: %s' % (path, 'dpkg owner ' + pkg if pkg else 'owned by no dpkg file list'))
        self.lines.append('### file %s %s' % (form, path))
        self.lines += kept(form, text)

    def listing(self, path, names):
        self.lines.append('### listing %s' % path)
        self.lines += sorted(names)

    def absent(self, path):
        if '### absent %s' % path not in self.lines:
            self.lines.append('### absent %s' % path)

    def exact(self, key, lines):
        self.lines.append('### lines %s' % key)
        self.lines += lines

    def write(self, name):
        d = os.path.join(OUT, self.fam if self.fam in FAM else 'common')
        os.makedirs(d, exist_ok=True)
        text = '\n'.join(self.lines) + '\n'
        # (A private range spelt in two parts, so that it is not itself a hit.)
        for bad in ('debian:', '/home/', '192' + '.168', '10.0.2.', 'PARTUUID', 'LOCKMARKER',
                    'update-desk-pi', 'machine-id', 'AAAA'):
            assert bad not in text.replace('00-update-desk-pi.rules', ''), (self.fam, name, bad)
        validate(text, '%s/%s' % (self.fam, name))
        with open(os.path.join(d, name), 'w', encoding='utf-8') as f:
            f.write(text)


def files_in(fam, sub):
    d = os.path.join(CAP, FAM[fam], 'capture', 'files', sub)
    return sorted(os.listdir(d)) if os.path.isdir(d) else []


def cap(fam, path):
    return capf(fam, 'capture/files' + path)


def absent_list(fam, area):
    out = []
    for l in capf(fam, 'capture/ABSENT.txt').splitlines():
        m = re.match(r'ABSENT %s: (?:directory )?(/\S+)$' % area, l)
        if m:
            out.append(m.group(1))
    return out


PAM_DEPS = [
    '/etc/security/pam_env.conf', '/etc/environment', '/etc/security/limits.conf',
    '/etc/security/group.conf', '/etc/login.defs', '/etc/systemd/logind.conf',
]


def pam(fam):
    d = Doc(fam, 'pam', 'PAM stacks and their module configuration (Batch 2.2)')
    etc = files_in(fam, 'etc/pam.d')
    usr = files_in(fam, 'usr/lib/pam.d')
    d.listing('/etc/pam.d', etc)
    d.listing('/usr/lib/pam.d', usr)
    for n in etc:
        d.file('hash', '/etc/pam.d/' + n, cap(fam, '/etc/pam.d/' + n))
    for n in usr:
        d.file('hash', '/usr/lib/pam.d/' + n, cap(fam, '/usr/lib/pam.d/' + n))
    d.note('Module configuration that the checked stacks declare (pam_env, pam_limits, pam_group,')
    d.note('pam_unix and pam_umask, pam_systemd). /etc/default/locale is judged by rule, not')
    d.note("fixture: it records the installer's locale choice.")
    for p in PAM_DEPS:
        d.file('hash', p, cap(fam, p))
    d.listing('/etc/security/limits.d', files_in(fam, 'etc/security/limits.d'))
    for n in files_in(fam, 'etc/security/limits.d'):
        d.file('hash', '/etc/security/limits.d/' + n, cap(fam, '/etc/security/limits.d/' + n))
    ul = files_in(fam, 'usr/lib/systemd/logind.conf.d')
    if ul:
        d.listing('/usr/lib/systemd/logind.conf.d', ul)
        for n in ul:
            d.file('hash', '/usr/lib/systemd/logind.conf.d/' + n,
                   cap(fam, '/usr/lib/systemd/logind.conf.d/' + n))
    for p in absent_list(fam, 'pam'):
        d.absent(p)
    d.write('pam.txt')


def nss(fam):
    d = Doc(fam, 'nss', 'name service switch and userdb (Batch 2.1)')
    d.file('hash', '/etc/nsswitch.conf', cap(fam, '/etc/nsswitch.conf'))
    ud = capf(fam, 'capture/nss/userdb-dirs.txt')
    for l in ud.splitlines():
        if l.startswith('ABSENT '):
            d.absent(l.split()[1])
    names = [l.split()[-1] for l in ud.splitlines() if l.startswith('srw') or l.startswith('-')]
    d.listing('/run/systemd/userdb', names)
    d.write('nss.txt')


def effective(fam, who):
    t = capf(fam, 'probes/matchuser/B-product-last/effective/%s.txt' % who)
    return [l.replace('update-desk-pi', '@PI@') for l in t.splitlines()]


def dropin(fam):
    """The product drop-in exactly as VM-0 tested it."""
    t = capf(fam, 'probes/matchuser/B-product-last/drop-ins.txt')
    t = t.split('--- /etc/ssh/sshd_config.d/90-update-desk.conf\n', 1)[1]
    return t.replace('update-desk-pi', '@PI@')


def ssh(fam):
    d = Doc(fam, 'ssh', 'the SSH server configuration and its effective settings (Batch 2.3)')
    d.file('hash', '/etc/ssh/sshd_config', cap(fam, '/etc/ssh/sshd_config'))
    d.note('The drop-in directory was empty at capture; the installed form holds the product')
    d.note("drop-in alone (derived, not captured; its name is a designer's call, E3 confirms).")
    d.listing('/etc/ssh/sshd_config.d', ['90-update-desk.conf'])
    d.note('`sshd -T` with the product drop-in installed. The control account, a synthetic other')
    d.note('account and the global answer were byte-identical, so one fixture stands for all three.')
    g = effective(fam, 'global')
    for who in ('alice', 'update-desk'):
        assert effective(fam, who) == g, (fam, who)
    d.exact('sshd-T-global', g)
    d.exact('sshd-T-pi', effective(fam, 'update-desk-pi'))
    d.write('ssh.txt')


def show_lines(text, keys):
    return sorted(l for l in text.splitlines() if l.split('=', 1)[0] in keys)


def scope_template(text):
    """The control session's captured scope, with its host values templated."""
    t = text.replace('RequiresMountsFor=/home/update-desk', 'RequiresMountsFor=@CONTROL_HOME@')
    t = t.replace(SUPP_CONTROL_UID, '@CONTROL_UID@')
    t = re.sub(r'Session \d+ of User update-desk', 'Session @SESSION@ of User @CONTROL@', t)
    t = re.sub(r'session-\d+\.scope', 'session-@SESSION@.scope', t)
    return t


def systemd(fam):
    d = Doc(fam, 'systemd', 'the unit search path and the user-manager template (Batch 2.4)')
    up = [l for l in capf(fam, 'capture/systemd/unit-paths.txt').splitlines() if l.startswith('/')]
    d.exact('unit-path', up)
    tpl = capf(fam, 'capture/systemd/user-template.txt')
    parts = re.split(r'^# (/\S+)\n', tpl, flags=re.M)
    for i in range(1, len(parts), 2):
        d.file('unit', parts[i], re.sub(r'^# exit \d+\n?', '', parts[i + 1], flags=re.M))
    ud = capf(fam, 'capture/systemd/user-dropin-dirs.txt')
    seen = {}
    for l in ud.splitlines():
        m = re.match(r'--- (/\S+)$', l)
        if m:
            seen.setdefault(os.path.dirname(m.group(1)), []).append(os.path.basename(m.group(1)))
        m = re.match(r'ABSENT (/\S+)$', l)
        if m:
            d.absent(m.group(1))
    for k in sorted(seen):
        d.listing(k, seen[k])
    for p in ('/usr/lib/systemd/system/user@0.service.d/10-login-barrier.conf',
              '/usr/lib/systemd/system/user-.slice.d/10-defaults.conf'):
        txt = ud.split('--- ' + p + '\n', 1)[1]
        txt = re.split(r'^(?:total \d+|ABSENT |--- |# exit)', txt, flags=re.M)[0]
        d.file('unit', p, txt)
    gens = {}
    cur = None
    for l in capf(fam, 'capture/systemd/generators.txt').splitlines():
        m = re.match(r'== (/\S+)$', l)
        if m:
            cur = m.group(1)
            gens[cur] = []
            continue
        m = re.match(r'ABSENT (/\S+)$', l)
        if m:
            d.absent(m.group(1))
            cur = None
            continue
        if cur and l.startswith('/'):
            gens[cur].append(os.path.basename(l.split('|')[0]))
    for k in sorted(gens):
        if not k.startswith('/lib/'):  # /lib is /usr/lib through the usrmerge link
            d.listing(k, gens[k])
    # The masks, as systemd reported them (supplementary capture).
    keys = {'Id', 'Names', 'Following', 'LoadState', 'ActiveState', 'SubState', 'FragmentPath',
            'SourcePath', 'DropInPaths', 'UnitFileState', 'MainPID', 'ControlGroup', 'Job',
            'NeedDaemonReload', 'Transient', 'CanStart'}
    uid = show_lines(supp(fam, 'supp1-masks/show-masked-uid.txt').replace(
        'user@' + SUPP_CONTROL_UID + '.service', '@SPELLING@'), keys)
    name = show_lines(supp(fam, 'supp1-masks/show-masked-name.txt').replace(
        'user@update-desk.service', '@SPELLING@'), keys)
    assert uid == name, (fam, uid, name)
    d.note('A persistently masked control spelling, as `systemctl show` gave it after the reload')
    d.note('(the numeric and the named spelling alike).')
    d.exact('masked-show', uid)
    # The control account's own SSH session scope (P307's P290 section 2
    # ruling), as the desk's own probe transport opens it: a remote command,
    # no `-t`, stdin not a terminal (third supplementary capture, form a;
    # review P308-C2). logind records it `Type=tty`, `Class=user`, as it
    # records a forced PTY: the binding judges nothing that differs.
    a = read(os.path.join(CAP, 'supp3', SUPP[fam], 'supp3-sessions', 'a-desk-form-no-pty.txt'))
    assert ' -T ' in a.split('\n', 1)[0] and '## tty: not a tty' in a
    sid = re.search(r'^## loginctl show-session (\d+) --all$', a, re.M).group(1)
    lg = a.split('## loginctl show-session %s --all\n' % sid, 1)[1].split('\n## ', 1)[0]
    body = a.split('--- /run/systemd/transient/session-%s.scope\n' % sid, 1)[1]
    body = body.split('ABSENT /run/systemd/transient/session-%s.scope.d/*' % sid, 1)[0]
    show = a.split('## systemctl show --all session-%s.scope\n' % sid, 1)[1].split('\n## ', 1)[0]
    d.note("The control account's SSH session scope, as logind wrote it for the desk's own probe")
    d.note('transport (no PTY), with the masks installed (the same on both families).')
    d.exact('session-scope-text', kept('unit', scope_template(body)))
    skeys = {'Id', 'Names', 'Slice', 'Requires', 'Requisite', 'Wants', 'BindsTo', 'PartOf',
             'Upholds', 'Conflicts', 'Before', 'After', 'FragmentPath', 'DropInPaths', 'Transient',
             'LoadState', 'UnitFileState', 'Description', 'RequiresMountsFor', 'ControlGroup',
             'Following', 'OnSuccess', 'OnFailure', 'Triggers', 'PropagatesStopTo', 'JoinsNamespaceOf'}
    props = {}
    for l in show.splitlines():
        k = l.split('=', 1)[0]
        if k in skeys and '=' in l:
            props[k] = l
    assert set(props) == skeys, sorted(skeys - set(props))
    d.note('Its properties (each list compared as a set of words: its order differs by family).')
    d.exact('session-scope-show', sorted(scope_template(v) for v in props.values()))
    d.note("logind's record of that session (`loginctl show-session`), the judged fields.")
    lkeys = {'User', 'Name', 'Service', 'Scope', 'Type', 'Class', 'Remote', 'State'}
    d.exact('session-logind', [scope_template(l).replace('Name=update-desk', 'Name=@CONTROL@')
                               for l in show_lines(lg, lkeys)])
    # Every stock `User=` assignment of the twelve directories.
    grep = read(os.path.join(CAP, 'supp1', 'netinst-with-sudo' if fam == 'netinst' else 'cloud',
                             'supp1-unit-grep', 'user-and-user-at.txt'))
    users = []
    for l in grep.splitlines():
        m = re.match(r'(/usr/lib/systemd/system/\S+):\d+:(User=.*)$', l)
        if m:
            users.append('%s %s' % (m.group(1), m.group(2)))
    d.note('Every `User=` assignment in the stock unit files (a grep of the twelve directories).')
    d.exact('stock-user-assignments', sorted(users))
    # The capsule manager template, whose `User=c-%i` is recognised narrowly
    # (review P307-C6; second supplementary capture).
    cap_txt = supp2(fam, 'supp2-capsule/capsule.txt')
    body = cap_txt.split('# /usr/lib/systemd/system/capsule@.service\n', 1)[1].split('\n# show\n', 1)[0]
    assert '# owner\nsystemd: /usr/lib/systemd/system/capsule@.service' in cap_txt
    d.own['/usr/lib/systemd/system/capsule@.service'] = 'systemd'
    d.file('unit', '/usr/lib/systemd/system/capsule@.service', body + '\n')
    # The escaped spelling's masked answer (second supplementary capture)
    # is the masked form above, its `Names=` printed quoted.
    esc = show_lines(supp2(fam, 'supp2-masks/show-escaped.txt'), keys)
    esc = [l.replace('Names="user@update\\\\x2ddesk.service"', 'Names=@SPELLING@')
           .replace('user@update\\x2ddesk.service', '@SPELLING@') for l in esc]
    assert sorted(esc) == uid, (fam, esc, uid)
    d.write('systemd.txt')


def polkit(fam):
    d = Doc(fam, 'polkit', 'the polkit authority, its rules and activation (Batch 2.5)')
    if fam != 'cloud':
        d.note('The absence form: polkitd not installed, the unit not loaded, no activation file;')
        d.note('the stray stock files shipped by systemd and dpkg are accepted.')
    sh = files_in(fam, 'usr/share/polkit-1/rules.d')
    d.listing('/usr/share/polkit-1/rules.d', sh)
    for n in sh:
        d.file('js', '/usr/share/polkit-1/rules.d/' + n, cap(fam, '/usr/share/polkit-1/rules.d/' + n))
    st = capf(fam, 'capture/polkit/state-at-capture.txt')
    d.exact('polkit.service', show_lines(st, {'Id', 'LoadState', 'FragmentPath', 'DropInPaths',
                                               'UnitFileState', 'Type', 'BusName'}))
    for l in capf(fam, 'capture/polkit/dirs-listing.txt').splitlines():
        if l.startswith('ABSENT '):
            d.absent(l.split()[1])
    for l in capf(fam, 'capture/ABSENT.txt').splitlines():
        m = re.match(r'ABSENT polkit: (/\S+)$', l)
        if m:
            d.absent(m.group(1))
    if fam == 'cloud':
        d.note('Installed form: the product rule alone in /etc (derived; the directory was empty).')
        d.listing('/etc/polkit-1/rules.d', ['00-update-desk-pi.rules'])
        d.file('lines', '/usr/share/dbus-1/system-services/org.freedesktop.PolicyKit1.service',
               cap(fam, '/usr/share/dbus-1/system-services/org.freedesktop.PolicyKit1.service'))
        d.file('xml', '/usr/share/dbus-1/system.d/org.freedesktop.PolicyKit1.conf',
               cap(fam, '/usr/share/dbus-1/system.d/org.freedesktop.PolicyKit1.conf'))
        u = capf(fam, 'capture/polkit/unit.txt')
        u = u.split('# /usr/lib/systemd/system/polkit.service\n', 1)[1]
        u = re.sub(r'^# exit \d+\n?', '', u, flags=re.M)
        d.file('unit', '/usr/lib/systemd/system/polkit.service', u)
        b = capf('cloud', 'probes/probe-polkit/after-bus.txt')
        d.note("The bus owner as `busctl --system status` gave it, active (the stable fields; the")
        d.note("UID fields are polkitd's, resolved by name).")
        d.exact('bus-owner', show_lines(b, {'Comm', 'Exe', 'CommandLine', 'CGroup', 'Unit', 'Slice',
                                             'UserUnit', 'UserSlice', 'Session', 'PPID', 'TTY'}))
        j = capf('cloud', 'probes/probe-polkit/journal-since-stop.txt')
        msgs = []
        for l in j.splitlines():
            m = re.match(r'\[\s*[0-9.]+\] \S+ polkitd\[\d+\]: (.*)$', l)
            if m:
                msgs.append(m.group(1))
        assert msgs[-2] == 'Finished loading, compiling and executing 2 rules', msgs
        msgs[-2] = 'Finished loading, compiling and executing 3 rules'
        d.note("The load report: the authority process's messages, text only. Captured with the two")
        d.note('stock rules ("executing 2 rules"); with the product rule the count 3 is DERIVED, not')
        d.note('captured (E3 confirms it).')
        d.exact('load-report', msgs)
        # polkitd's runtime credentials, as the kernel reported them for the
        # running authority (third supplementary capture), and the account
        # lines they come from: the positive fixture for the launch rule
        # (review P308-C1).
        st = read(os.path.join(CAP, 'supp3', 'cloud', 'supp3-polkit', 'proc-status.txt'))
        d.note("polkitd's runtime credentials (/proc/<pid>/status of the running authority).")
        d.exact('polkitd-runtime', [' '.join(l.split()) for l in st.splitlines()
                                    if re.match(r'(Uid|Gid|Groups):', l)])
        ac = read(os.path.join(CAP, 'supp3', 'cloud', 'supp3-polkit', 'accounts.txt'))
        d.note('The account lines they come from (passwd and group).')
        d.exact('polkitd-accounts', [l for l in ac.splitlines() if l.startswith('polkitd:x:')])
        un = read(os.path.join(CAP, 'supp3', 'cloud', 'supp3-polkit', 'unit.txt'))
        d.note("systemd's launch properties of polkit.service.")
        d.exact('polkitd-launch', [l for l in un.splitlines()
                                   if re.match(r'(User|Group|SupplementaryGroups|DynamicUser)=', l)])
    d.write('polkit.txt')


PRODUCT_RULE = '''// Update Desk Pi: deny every polkit action to Pi's dedicated identity.
polkit.addRule(function(action, subject) {
    if (subject.user == "@PI@") {
        return polkit.Result.NO;
    }
});
'''


def common():
    d = Doc('both', 'product', "the product's own installed forms (designer's calls)")
    d.note("Pi's SSH drop-in, exactly the form VM-0 passed on both families (Match User PASS).")
    d.file('hash', '/etc/ssh/sshd_config.d/90-update-desk.conf', dropin('cloud'))
    assert dropin('netinst') == dropin('cloud')
    d.note('The polkit denial rule (P290 section 1; P299-C1: its basename sorts first). Not captured:')
    d.note('Batch 3 installs it on cloud; E3 shows its load and effect.')
    d.file('js', '/etc/polkit-1/rules.d/00-update-desk-pi.rules', PRODUCT_RULE)
    d.write('product.txt')


UUID = re.compile(r'[0-9a-f]{8}((?:-|\\x2d)[0-9a-f]{4}){3}(?:-|\\x2d)[0-9a-f]{12}')


IFACE = re.compile(r'(-i )([A-Za-z0-9_.-]+)')
# A FAT file system's volume serial, as fstab-generator names it by UUID.
SERIAL = re.compile(r'(by(?:-|\\x2d)uuid[/-])([0-9A-Fa-f]{4})(-|\\x2d)([0-9A-Fa-f]{4})(?![0-9A-Fa-f])')
# The one UUID-shaped value a stock file may keep: systemd's public EFI
# vendor GUID for the hibernation location (systemd-hibernate-clear.service).
PUBLIC_UUIDS = {'8cf2644b-4b0b-428f-9387-6d876050dc67'}


def uuid_tokens(text):
    return {m.group(0).replace('\\x2d', '-') for m in UUID.finditer(text)}


def captured_identifiers():
    """Host identifiers read from the capture itself at generation time
    (review P308-C3: no captured value is written into the repository,
    this script included): every UUID-shaped token of the capture trees
    that is not public, the network interfaces generators name, and the
    guests' host names in journal lines."""
    found = set()
    for root in [os.path.join(CAP, d) for d in ('cloud', 'netinst-with-sudo', 'supp1', 'supp2')]:
        for d, dirs, files in os.walk(root):
            dirs[:] = [x for x in dirs if x != 'private']
            for f in files:
                try:
                    t = read(os.path.join(d, f))
                except (UnicodeDecodeError, OSError):
                    continue
                found |= uuid_tokens(t) - PUBLIC_UUIDS
                found |= {m.group(2) + '-' + m.group(4) for m in SERIAL.finditer(t)}
                found |= {m.group(2) for m in IFACE.finditer(t) if re.match(r'(en|eth|wl)', m.group(2))} - {'eth0'}
                found |= set(re.findall(r'\] ([A-Za-z0-9][A-Za-z0-9-]*) (?:systemd|polkitd|dbus-daemon|sshd)\[', t))
    found = {x for x in found if x and set(x.replace('-', '')) != {'0'}}
    assert found, 'no identifier derived from the capture'
    return found


def validate(text, what):
    """Every UUID-shaped token left is the zero form or public, and no host
    identifier the capture holds appears."""
    for u in uuid_tokens(text):
        assert set(u.replace('-', '')) == {'0'} or u in PUBLIC_UUIDS, (what, 'a UUID')
    for m in SERIAL.finditer(text):
        assert m.group(2) + m.group(4) == '00000000', (what, 'a file system serial')
    for x in IDENTIFIERS:
        assert x not in text, (what, 'a captured identifier')


def synthetic(path, text):
    """Per-boot runtime content scrubbed of host identifiers: partition
    UUIDs (in names and text), the interface name, and the capture login's
    own scope, rewritten as the synthetic account alice's."""
    if path.startswith('/run/'):
        def zero(m):
            parts = re.split(r'(-|\\x2d)', m.group(0))
            return ''.join(x if x in ('-', '\\x2d') else '0' * len(x) for x in parts)
        path, text = UUID.sub(zero, path), UUID.sub(zero, text)
        serial = lambda m: m.group(1) + '0000' + m.group(3) + '0000'
        path, text = SERIAL.sub(serial, path), SERIAL.sub(serial, text)
        # The network interface a generator names (`-i <name>`).
        text = IFACE.sub(r'\1eth0', text)
        if path.startswith('/run/systemd/transient/session-'):
            guest = 'deb' + 'ian'  # the image's own account, spelt so that it is not a hit
            text = (text.replace('/home/' + guest, '/home/alice').replace('User ' + guest, 'User alice')
                    .replace('1000', '1001'))
    return path, text


def corpus():
    """common/stock-units.txt: every stock unit file and link of the twelve
    directories on both families (second supplementary capture), for the
    test that the strict unit reader accepts them all. Test input judged by
    rule, never a fixture an entry is compared with; per-boot content is
    scrubbed. Records: `### unit <families> <path> <bytes>` then exactly
    that many bytes and a newline; `### link <families> <path> <target>`."""
    recs = {}
    for fam in ('cloud', 'netinst'):
        base = os.path.join(CAP, 'supp2', fam, 'supp2-tree')
        for l in read(os.path.join(base, 'index.txt')).splitlines():
            f = l.split('|')
            if l.startswith('ABSENT') or len(f) < 7:
                continue
            path, kind = f[0], f[1]
            assert f[2] == 'root:0' and f[3] == 'root:0', l
            if kind == 'f':
                text = read(os.path.join(base, 'files') + path)
                path, text = synthetic(path, text)
                key = ('unit', path, text)
            elif kind == 'l':
                lp, target = synthetic(path, f[6])
                key = ('link', lp, target)
            else:
                continue
            recs.setdefault(key, []).append(fam)
    out = []
    for (kind, path, x), fams in sorted(recs.items()):
        assert ' ' not in path and ' ' not in (x if kind == 'link' else '')
        if kind == 'unit':
            out.append('### unit %s %s %d\n%s\n' % (','.join(fams), path, len(x.encode()), x))
        else:
            out.append('### link %s %s %s\n' % (','.join(fams), path, x))
    head = ('## Update Desk Pi: profile debian13-stock 1: every stock unit file and link of the twelve\n'
            '## unit directories on both families (second supplementary capture, before any mask),\n'
            '## per-boot content scrubbed of host identifiers. Test input for the strict unit reader,\n'
            '## judged by rule; never compared as a fixture. Made by scripts/gen-profile-fixtures.py.\n')
    text = head + ''.join(out)
    for bad in ('/home/' + 'deb' + 'ian', 'User ' + 'deb' + 'ian', '192' + '.168', 'LOCKMARKER'):
        assert bad not in text, bad
    validate(text, 'common/stock-units.txt')
    with open(os.path.join(OUT, 'common', 'stock-units.txt'), 'w', encoding='utf-8') as f:
        f.write(text)


def manifest():
    """MANIFEST.sha256: each fixture file's SHA-256 and this generator's
    own, which `ud_root_proto::fixtures`' tests check, so the committed
    fixtures cannot drift from the generator unnoticed (without the
    capture, which stays outside the repository)."""
    lines = []
    for fam in sorted(list(FAM) + ['common']):
        d = os.path.join(OUT, fam)
        for name in sorted(os.listdir(d)):
            with open(os.path.join(d, name), 'rb') as f:
                lines.append('%s  %s/%s' % (hashlib.sha256(f.read()).hexdigest(), fam, name))
    with open(os.path.abspath(__file__), 'rb') as f:
        lines.append('%s  generator:scripts/gen-profile-fixtures.py' % hashlib.sha256(f.read()).hexdigest())
    with open(os.path.join(OUT, 'MANIFEST.sha256'), 'w', encoding='utf-8') as f:
        f.write('\n'.join(lines) + '\n')


IDENTIFIERS = captured_identifiers()
for fam in FAM:
    pam(fam)
    nss(fam)
    ssh(fam)
    systemd(fam)
    polkit(fam)
common()
corpus()
manifest()
print('fixtures written to', os.path.normpath(OUT))
