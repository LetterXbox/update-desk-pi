//! The tests' stock host: each family's fixtures laid out as root would
//! read them, with synthetic accounts (`update-desk`, UID 990; Pi
//! `update-desk-pi`, UID 989; the enrolled `alice`, UID 1001, in `sudo`) and
//! the trusted-base answers VM-0 recorded. Tests change one thing and look
//! for the refusal.

use ud_root_proto::fixtures::{self, Area, Section, Vars};
use ud_root_proto::profile::{Family, PI_KEY_DIR, PRODUCT_POLKIT_RULE, pi_key_file};

use super::polkit::{Authority, Owner, RuleInstalled};
use super::ssh::Effective;
use super::systemd::{Graph, Probe, SSHD_SESSION};
use super::{Answer, Meta, Names, Node, Snapshot};

pub const CONTROL: &str = "update-desk";
pub const PI: &str = "update-desk-pi";

/// Synthetic account files: a few stock system accounts with the captured
/// field forms (`*`, `!*`, `!`), the product's two accounts and one
/// enrolled account. Not a capture.
const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash
daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin
bin:x:2:2:bin:/bin:/usr/sbin/nologin
_apt:x:42:65534::/nonexistent:/usr/sbin/nologin
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
systemd-network:x:998:998:systemd Network Management:/:/usr/sbin/nologin
messagebus:x:996:996:System Message Bus:/nonexistent:/usr/sbin/nologin
sshd:x:985:65534:sshd user:/run/sshd:/usr/sbin/nologin
polkitd:x:988:988:User for polkitd:/:/usr/sbin/nologin
update-desk:x:990:990::/home/update-desk:/bin/sh
update-desk-pi:x:989:989::/home/update-desk-pi:/bin/sh
alice:x:1001:1001::/home/alice:/bin/bash
";
const GROUP: &str = "root:x:0:
daemon:x:1:
bin:x:2:
adm:x:4:
disk:x:6:
sudo:x:27:alice
shadow:x:42:
staff:x:50:
users:x:100:
nogroup:x:65534:
systemd-network:x:998:
messagebus:x:996:
polkitd:x:988:
update-desk:x:990:
update-desk-pi:x:989:
alice:x:1001:
";
const SHADOW: &str = "root:ROOTFIELD:20741:0:99999:7:::
daemon:*:20741:0:99999:7:::
bin:*:20741:0:99999:7:::
_apt:*:20741:0:99999:7:::
nobody:*:20741:0:99999:7:::
systemd-network:!*:20741:::::1:
messagebus:!*:20741::::::
sshd:!*:20741::::::
polkitd:!*:20741::::::
update-desk:*:20773:0:99999:7:::
update-desk-pi:*:20773::::::
alice:!:20773:0:99999:7:::
";
const GSHADOW: &str = "root:*::
daemon:*::
bin:*::
adm:*::
disk:*::
sudo:*::alice
shadow:*::
staff:*::
users:*::
nogroup:*::
systemd-network:!*::
messagebus:!*::
polkitd:!*::
update-desk:!::
update-desk-pi:!::
alice:!::
";

/// The captured `ssh.service` (the same on both families).
const SSH_SERVICE: &str = "[Unit]
Description=OpenBSD Secure Shell server
Documentation=man:sshd(8) man:sshd_config(5)
After=network.target nss-user-lookup.target auditd.service
ConditionPathExists=!/etc/ssh/sshd_not_to_be_run
[Service]
EnvironmentFile=-/etc/default/ssh
ExecStartPre=/usr/sbin/sshd -t
ExecStart=/usr/sbin/sshd -D $SSHD_OPTS
ExecReload=/usr/sbin/sshd -t
ExecReload=/bin/kill -HUP $MAINPID
KillMode=process
Restart=on-failure
RestartPreventExitStatus=255
Type=notify
RuntimeDirectory=sshd
RuntimeDirectoryMode=0755
[Install]
WantedBy=multi-user.target
Alias=sshd.service
";
/// The captured `sshd-keygen.service`.
const SSHD_KEYGEN: &str = "[Unit]
Description=Generate sshd host keys on first boot
ConditionFirstBoot=yes
ConditionPathIsReadWrite=/etc/ssh
ConditionPathIsSymbolicLink=!/etc/ssh
Before=ssh.service sshd.service sshd@.service
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=ssh-keygen -A
[Install]
WantedBy=ssh.service sshd.service sshd@.service ssh.socket
";

const FILE: Meta = Meta {
    uid: 0,
    gid: 0,
    mode: 0o100644,
    nlink: 1,
    acl: false,
};
const DIR: Meta = Meta {
    uid: 0,
    gid: 0,
    mode: 0o40755,
    nlink: 2,
    acl: false,
};

/// The second supplementary capture's stock unit tree, both families
/// (test input, judged by rule): `(families, path, unit text or link
/// target, is a link)`.
const CORPUS: &str =
    include_str!("../../../ud-root-proto/fixtures/debian13-stock/common/stock-units.txt");

pub struct Entry {
    pub families: Vec<&'static str>,
    pub path: &'static str,
    /// The unit's text, or the link's target.
    pub body: &'static str,
    pub link: bool,
}

/// The stock unit tree's entries.
pub fn corpus() -> Vec<Entry> {
    let mut out = Vec::new();
    let mut rest = CORPUS;
    while let Some(i) = rest.find("### ") {
        rest = &rest[i + 4..];
        let (head, after) = rest.split_once('\n').expect("a record header");
        let w: Vec<&str> = head.split(' ').collect();
        let families = w[1].split(',').collect();
        if w[0] == "unit" {
            let n: usize = w[3].parse().expect("a length");
            out.push(Entry {
                families,
                path: w[2],
                body: &after[..n],
                link: false,
            });
            rest = &after[n..];
        } else {
            assert_eq!(w[0], "link");
            out.push(Entry {
                families,
                path: w[2],
                body: w[3],
                link: true,
            });
            rest = after;
        }
    }
    out
}

/// Sets `path` and enters it in its directory's listing.
fn put(snap: &mut Snapshot, path: &str, node: Node) {
    snap.set(path, node, Some(FILE));
    register(snap, path);
}

/// Enters `path`'s name in its parent's listing; a parent not recorded, or
/// recorded absent, becomes a directory holding it.
fn register(snap: &mut Snapshot, path: &str) {
    let Some((parent, name)) = path.rsplit_once('/') else {
        return;
    };
    if parent.is_empty() || name.is_empty() {
        return;
    }
    match snap.entries.get_mut(parent) {
        Some((Node::Dir(names), _)) => {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        }
        Some((Node::Absent, _)) | None => {
            snap.set(parent, Node::Dir(vec![name.to_owned()]), Some(DIR));
            register(snap, parent);
        }
        Some(_) => {}
    }
}

/// A host as the check would see it.
pub struct Host {
    pub snap: Snapshot,
    pub enrolled: Vec<String>,
    pub effective: Effective,
    pub graph: Graph,
    pub authority: Authority,
}

fn text_of(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|l| fixtures::templated(l, &Vars::names(CONTROL, PI)) + "\n")
        .collect()
}

impl Host {
    pub fn stock(f: Family) -> Host {
        let mut snap = Snapshot::default();
        let mut sets: Vec<fixtures::Set> =
            [Area::Pam, Area::Nss, Area::Ssh, Area::Systemd, Area::Polkit]
                .into_iter()
                .map(|a| fixtures::set(f, a))
                .collect();
        sets.push(fixtures::product());
        for s in &sets {
            for sec in &s.sections {
                match sec {
                    Section::File { path, lines, .. } => {
                        if *path == PRODUCT_POLKIT_RULE && f == Family::Netinst {
                            continue;
                        }
                        snap.set(path, Node::File(text_of(lines)), Some(FILE));
                    }
                    Section::Listing { path, names } => snap.set(
                        path,
                        Node::Dir(names.iter().map(|n| (*n).to_owned()).collect()),
                        Some(DIR),
                    ),
                    Section::Absent { path } => snap.set(path, Node::Absent, None),
                    Section::Lines { .. } => {}
                }
            }
        }
        let locale = match f {
            Family::Cloud => "LANG=C.UTF-8\n",
            Family::Netinst => "#  File generated by update-locale\nLANG=\"en_US.UTF-8\"\n",
        };
        // The captured link to `../locale.conf`, and its target.
        snap.set(
            super::pam::LOCALE,
            Node::Link(super::pam::LOCALE_LINK.into()),
            Some(FILE),
        );
        snap.set(
            super::pam::LOCALE_CONF,
            Node::File(locale.into()),
            Some(FILE),
        );
        let root = match f {
            Family::Cloud => "*",
            Family::Netinst => "$y$j9T$synthetic$synthetic",
        };
        for (p, t, m) in [
            ("/etc/passwd", PASSWD.to_owned(), FILE),
            ("/etc/group", GROUP.to_owned(), FILE),
            (
                "/etc/shadow",
                SHADOW.replace("ROOTFIELD", root),
                Meta {
                    gid: 42,
                    mode: 0o100640,
                    ..FILE
                },
            ),
            (
                "/etc/gshadow",
                GSHADOW.to_owned(),
                Meta {
                    gid: 42,
                    mode: 0o100640,
                    ..FILE
                },
            ),
        ] {
            snap.set(p, Node::File(t), Some(m));
        }
        // Pi's product key and its directories.
        let key = pi_key_file(PI);
        snap.set(
            PI_KEY_DIR,
            Node::Dir(vec![key.rsplit('/').next().unwrap().to_owned()]),
            Some(DIR),
        );
        snap.set(
            &key,
            Node::File("restrict ssh-ed25519 c3ludGhldGljLXByb2R1Y3Qta2V5\n".into()),
            Some(FILE),
        );
        for d in ["/etc/ssh", "/etc", "/"] {
            snap.set(d, Node::Dir(Vec::new()), Some(DIR));
        }
        // The unit search path: the directories VM-0 found, the captured
        // units, the masks and a few generated and transient entries.
        let sd = fixtures::set(f, Area::Systemd);
        for d in sd.lines("unit-path").unwrap() {
            let present = [
                "/run/systemd/transient",
                "/run/systemd/generator.early",
                "/etc/systemd/system",
                "/run/systemd/system",
                "/run/systemd/generator",
                "/usr/lib/systemd/system",
            ];
            if present.contains(d) {
                snap.set(d, Node::Dir(Vec::new()), Some(DIR));
            } else {
                snap.set(d, Node::Absent, None);
            }
        }
        // The fixtures' template, drop-in directories and (cloud) polkit
        // unit go into the vendor directory's listing.
        for p in [
            "/usr/lib/systemd/system/user@.service",
            "/usr/lib/systemd/system/user@.service.d",
            "/usr/lib/systemd/system/user@0.service.d",
            "/usr/lib/systemd/system/user-.slice.d",
            "/usr/lib/systemd/system/polkit.service",
            "/usr/lib/systemd/system/capsule@.service",
        ] {
            if snap.recorded(p) {
                register(&mut snap, p);
            }
        }
        put(
            &mut snap,
            "/usr/lib/systemd/system/ssh.service",
            Node::File(SSH_SERVICE.into()),
        );
        put(
            &mut snap,
            "/usr/lib/systemd/system/sshd-keygen.service",
            Node::File(SSHD_KEYGEN.into()),
        );
        for (p, t) in [
            (
                "/etc/systemd/system/sshd.service",
                "/usr/lib/systemd/system/ssh.service",
            ),
            (
                "/etc/systemd/system/multi-user.target.wants/ssh.service",
                "/usr/lib/systemd/system/ssh.service",
            ),
            ("/etc/systemd/system/user@990.service", "/dev/null"),
            ("/etc/systemd/system/user@update-desk.service", "/dev/null"),
            (
                "/etc/systemd/system/user@update\\x2ddesk.service",
                "/dev/null",
            ),
            (
                "/run/systemd/generator/getty.target.wants/serial-getty@ttyS0.service",
                "/usr/lib/systemd/system/serial-getty@.service",
            ),
            (
                "/run/systemd/generator/local-fs.target.wants/systemd-remount-fs.service",
                "/usr/lib/systemd/system/systemd-remount-fs.service",
            ),
        ] {
            put(&mut snap, p, Node::Link(t.into()));
        }
        // The generated links' targets (synthetic texts: not captured).
        for p in [
            "/usr/lib/systemd/system/serial-getty@.service",
            "/usr/lib/systemd/system/systemd-remount-fs.service",
        ] {
            put(
                &mut snap,
                p,
                Node::File("[Unit]\nDescription=Synthetic\n".into()),
            );
        }
        // Every captured stock `User=` assignment, each in a synthetic unit
        // holding the captured line (the units' other text was not
        // captured); the template and polkit's unit are the fixtures.
        for l in sd.lines("stock-user-assignments").unwrap() {
            let (path, line) = l.split_once(' ').unwrap();
            if !snap.recorded(path) {
                put(&mut snap, path, Node::File(format!("[Service]\n{line}\n")));
            }
        }
        // Another account's SSH session scope, as logind writes it
        // (synthetic: the captured control form with alice's values).
        let alice = Vars {
            control: "alice",
            control_uid: "1001",
            control_home: "/home/alice",
            session: "6",
            ..Vars::default()
        };
        let scope_text = |v: &Vars<'_>| -> String {
            sd.lines("session-scope-text")
                .unwrap()
                .iter()
                .map(|l| fixtures::templated(l, v) + "\n")
                .collect()
        };
        put(
            &mut snap,
            "/run/systemd/transient/session-6.scope",
            Node::File(scope_text(&alice)),
        );
        // The checking connection's own scope, its session and its chain.
        let control = Vars {
            control: CONTROL,
            control_uid: "990",
            control_home: "/home/update-desk",
            session: "7",
            ..Vars::default()
        };
        put(
            &mut snap,
            "/run/systemd/transient/session-7.scope",
            Node::File(scope_text(&control)),
        );
        let tl = |key: &str, v: &Vars<'_>| -> String {
            sd.lines(key)
                .unwrap()
                .iter()
                .map(|l| fixtures::templated(l, v) + "\n")
                .collect()
        };
        let probe = Probe {
            cgroup: Some("/user.slice/user-990.slice/session-7.scope".into()),
            // The desk's own probe transport (third supplementary
            // capture, form a): `sudo` under `sh -c`, the connection's
            // `sshd-session: <control>@notty` and its root `[priv]`
            // process (logind's leader), the listener, PID 1.
            ancestors: vec![
                (1502, "/usr/bin/sudo".into(), 990),
                (1501, "/usr/bin/dash".into(), 990),
                (1430, SSHD_SESSION.into(), 990),
                (1429, SSHD_SESSION.into(), 0),
                (700, "/usr/sbin/sshd".into(), 0),
                (1, "/usr/lib/systemd/systemd".into(), 0),
            ],
            session: Answer::Text(format!(
                "Id=7\nLeader=1429\n{}",
                tl("session-logind", &control)
            )),
            scope: Answer::Text(tl("session-scope-show", &control)),
        };
        let graph = Graph {
            unit_path: Answer::Text(text_of(sd.lines("unit-path").unwrap())),
            shows: [
                "user@990.service",
                "user@update-desk.service",
                "user@update\\x2ddesk.service",
            ]
            .into_iter()
            .map(|s| {
                let v = Vars {
                    spelling: s,
                    ..Vars::default()
                };
                // systemd prints a name with an escape quoted, its
                // backslashes doubled (VM-0's escaped-instance capture).
                let mut t = tl("masked-show", &v);
                if s.contains('\\') {
                    let quoted = format!("Names=\"{}\"", s.replace('\\', "\\\\"));
                    t = t.replace(&format!("Names={s}"), &quoted);
                }
                (s.to_owned(), Answer::Text(t))
            })
            .collect(),
            jobs: Answer::Text("No jobs running.\n".into()),
            probe,
        };
        let ssh = fixtures::set(f, Area::Ssh);
        let global = Answer::Text(text_of(ssh.lines("sshd-T-global").unwrap()));
        let effective = Effective {
            global: global.clone(),
            control: global.clone(),
            other: global,
            pi: Answer::Text(text_of(ssh.lines("sshd-T-pi").unwrap())),
        };
        let pk = fixtures::set(f, Area::Polkit);
        let unit =
            text_of(pk.lines("polkit.service").unwrap()) + "ActiveState=inactive\nMainPID=0\n";
        if f == Family::Cloud {
            for d in ["/etc/polkit-1", "/usr", "/usr/share", "/usr/share/polkit-1"] {
                if !snap.recorded(d) {
                    snap.set(d, Node::Dir(Vec::new()), Some(DIR));
                }
                let n = snap.get(d).clone();
                snap.set(d, n, Some(DIR));
            }
            snap.set(
                "/etc/polkit-1/rules.d",
                Node::Dir(vec!["00-update-desk-pi.rules".into()]),
                Some(Meta {
                    gid: 988,
                    mode: 0o40750,
                    ..DIR
                }),
            );
        }
        let authority = Authority {
            installed: f == Family::Cloud,
            unit: Answer::Text(unit),
            owner: Owner::None,
            activatable: Some(f == Family::Cloud),
            processes: Vec::new(),
            journal: Answer::Missing,
            boot_id: "boot-a".into(),
            transition_complete: true,
            rule_installed: Some(RuleInstalled {
                boot_id: "boot-a".into(),
                ticks: 5000,
            }),
        };
        Host {
            snap,
            enrolled: vec!["alice".into()],
            effective,
            graph,
            authority,
        }
    }

    /// The stock host with the whole captured stock unit tree of `f` laid
    /// out in its unit directories (replacing the synthetic stand-ins).
    pub fn stock_tree(f: Family) -> Host {
        let mut h = Host::stock(f);
        for e in corpus() {
            if !e.families.contains(&f.as_str()) {
                continue;
            }
            let node = match e.link {
                true => Node::Link(e.body.to_owned()),
                false => Node::File(e.body.to_owned()),
            };
            put(&mut h.snap, e.path, node);
        }
        h
    }

    /// The captured bus owner, active, as process `pid`.
    pub fn bus_owner(pid: u32) -> String {
        let pk = fixtures::set(Family::Cloud, Area::Polkit);
        let mut t = format!("PID={pid}\n");
        for k in [
            "UID", "EUID", "SUID", "FSUID", "GID", "EGID", "SGID", "FSGID",
        ] {
            t.push_str(&format!("{k}=988\n"));
        }
        t + &text_of(pk.lines("bus-owner").unwrap())
    }

    pub fn names(&self) -> Names<'_> {
        Names {
            control: CONTROL,
            pi: PI,
            enrolled: &self.enrolled,
        }
    }

    fn text(&self, path: &str) -> String {
        match self.snap.get(path) {
            Node::File(t) => t.clone(),
            other => panic!("{path} is {other:?}"),
        }
    }

    pub fn edit(&mut self, path: &str, f: impl FnOnce(&str) -> String) {
        let t = f(&self.text(path));
        self.file(path, &t);
    }

    pub fn append(&mut self, path: &str, s: &str) {
        let t = self.text(path) + s;
        self.file(path, &t);
    }

    /// Writes a file, entering it in its directory's listing.
    pub fn file(&mut self, path: &str, text: &str) {
        let m = self.snap.meta(path).unwrap_or(FILE);
        self.snap.set(path, Node::File(text.to_owned()), Some(m));
        register(&mut self.snap, path);
    }

    pub fn dir(&mut self, path: &str, names: &[&str]) {
        self.snap.set(
            path,
            Node::Dir(names.iter().map(|n| (*n).to_owned()).collect()),
            Some(DIR),
        );
        register(&mut self.snap, path);
    }

    /// Adds the file `name` with `text` to the directory `dir`.
    pub fn add_entry(&mut self, dir: &str, name: &str, text: &str) {
        self.file(&format!("{dir}/{name}"), text);
    }

    pub fn link(&mut self, path: &str, target: &str) {
        self.snap
            .set(path, Node::Link(target.to_owned()), Some(FILE));
        register(&mut self.snap, path);
    }

    /// Lists `name` in the directory `dir` without recording the entry, as
    /// a reader that missed it would.
    pub fn listed_unread(&mut self, dir: &str, name: &str) {
        if let Some((Node::Dir(names), _)) = self.snap.entries.get_mut(dir) {
            names.push(name.to_owned());
        }
    }

    /// Removes `path`, and its name from its directory's listing.
    pub fn absent(&mut self, path: &str) {
        self.snap.set(path, Node::Absent, None);
        if let Some((parent, name)) = path.rsplit_once('/')
            && let Some((Node::Dir(names), _)) = self.snap.entries.get_mut(parent)
        {
            names.retain(|n| n != name);
        }
    }

    pub fn unreadable(&mut self, path: &str) {
        self.snap.set(path, Node::Unreadable, None);
    }

    pub fn meta(&mut self, path: &str, uid: u32, gid: u32, mode: u32, acl: bool) {
        let node = self.snap.get(path).clone();
        self.snap.set(
            path,
            node,
            Some(Meta {
                uid,
                gid,
                mode,
                nlink: 1,
                acl,
            }),
        );
    }

    pub fn copy_from(&mut self, other: &Host, path: &str) {
        let node = other.snap.get(path).clone();
        self.snap.set(path, node, other.snap.meta(path));
    }

    /// A local account `name` with `uid`, primary `gid` and shadow `field`.
    pub fn add_user(&mut self, name: &str, uid: u32, gid: u32, field: &str) {
        self.append(
            "/etc/passwd",
            &format!("{name}:x:{uid}:{gid}::/nonexistent:/usr/sbin/nologin\n"),
        );
        self.append("/etc/shadow", &format!("{name}:{field}:20773::::::\n"));
    }

    pub fn edit_answer(&self, a: &Answer, f: impl FnOnce(&str) -> String) -> Answer {
        match a {
            Answer::Text(t) => Answer::Text(f(t)),
            other => other.clone(),
        }
    }
}
