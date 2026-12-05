//! Recording stubs for the root-ns tests (built only with `test-hooks`).
//! Installed in the synthetic root as `/usr/bin/systemd-run`,
//! `/usr/bin/systemctl` and `/usr/bin/true`; each call appends its program,
//! arguments and environment to `/stub/calls.jsonl`.
//!
//! - `systemd-run`: by `/stub/mode`: `ok` (the default) marks the unit
//!   loaded (`/stub/units/<unit>`, holding its `ExecStopPost` line);
//!   `fail-now` also starts, in the background, what systemd does when a
//!   start fails at once (runs `ExecStopPost` with `SERVICE_RESULT=exit-code`,
//!   then unloads the unit); `submit-error` exits 1 and marks nothing.
//! - `systemctl show`: the marked unit as loaded and active, any other as
//!   not found. `/stub/show-fails` makes it exit 1.
//!   `run-now` also runs the unit's command at once, as the system
//!   manager would, with a manager environment that conflicts with the
//!   wrapper's fixed one ([`MANAGER_ENV`]).
//! - `systemctl stop`: for a marked unit, runs its `ExecStopPost` as
//!   systemd would after a stop, then unloads it. `ExecStopPost`'s and the
//!   action's output go where systemd sends them: appended to the unit's
//!   `StandardOutput=append:` file. If that does not finish
//!   within 60 s (the lock was held), it is killed and `/stub/blocked`
//!   written. With `/stub/stop-mode` holding `fail-keep-loaded`, the
//!   result is recorded but the unit stays loaded and `stop` exits 1, as a
//!   stop that failed or timed out after `ExecStopPost` ran.
//!
//! Before running `ExecStopPost`, the stub writes `/proc/self/cgroup` (a
//! plain file in the synthetic root) naming the unit's control group.
//!
//! For the unit check (PLAN Task 27 Part C1):
//! - `systemctl show --property=… -- <unit>…`: for each unit, in order and
//!   separated by blank lines, `/stub/show/<unit>` if it exists, else a
//!   *not found* block. `/stub/show-fails` makes it exit 1.
//! - `systemctl list-units --all --plain --no-legend --full -- <pattern>…`:
//!   each line of `/stub/loaded` whose unit matches a pattern.
//! - `dpkg-query --show --showformat=… <pkg>`: `/stub/dpkg/<pkg>/status`,
//!   else exit 1 with nothing on standard output; `--listfiles <pkg>`:
//!   `/stub/dpkg/<pkg>/list`; `--control-show <pkg> md5sums`:
//!   `/stub/dpkg/<pkg>/md5sums`.
//! - `dpkg-deb --show --showformat=… <deb>`: `<deb>.control`;
//!   `--fsys-tarfile <deb>`: the file itself, which the tests write as a
//!   plain tar archive; `--ctrl-tarfile <deb>`: `<deb>.ctrl` (or the
//!   content-named `/stub/debs/<sha256>.ctrl`), else an empty archive.
//! - `dpkg-query --show --showformat=${Conffiles}… <pkg>`:
//!   `/stub/dpkg/<pkg>/conffiles`, else nothing (review P247-C2).
//!
//! For the apt verbs (PLAN Task 27 Part C2a):
//! - `apt-get`: its mode is `simulate` (`-s`), `version` (`--version`),
//!   `download` (`--download-only`), `update` or `install` (anything
//!   else). It prints
//!   `/stub/apt/<mode>.out` on standard output and `/stub/apt/<mode>.err`
//!   on standard error, and exits with `/stub/apt/<mode>.exit` (0 if
//!   absent). In `download` mode it then copies each `<from> <to>` line of
//!   `/stub/apt/download.copy`, as apt fetching into its cache.
//! - `systemd-run` in `/stub/mode` `run-to-end`: marks the unit loaded,
//!   then in the background, as the manager would, writes
//!   `/proc/self/cgroup` for the unit, runs its command with the manager's
//!   environment and the unit's output file, and then its `ExecStopPost`
//!   with the command's result, and unloads it.
//! - `systemctl daemon-reload`: moves every file of `/stub/reload/` into
//!   `/stub/show/`, so the view is current afterwards.
//! - `apt-get` in `install` mode (review P158): first copies each `<from>
//!   <to>` line of `/stub/apt/install.copy` (a file changed after the
//!   check), then runs the `DPkg::Pre-Install-Pkgs::=` hook it was given,
//!   as apt would, without a shell (split at spaces), with
//!   `/stub/apt/hook.in` on standard input. A failing hook aborts it with
//!   exit 100; otherwise it appends a line to `/stub/apt/dpkg-ran`, as
//!   dpkg running, and with `/stub/apt/install.hang` waits (at most 60 s)
//!   for `/stub/apt/install.go`. With `/stub/apt/hook.repeat` it runs the
//!   hook a second time on `/stub/apt/hook2.in` (exit statuses go to
//!   `/stub/apt/hook.status`). With `/stub/apt/install.kill` it writes
//!   `/stub/apt/kill-step` after dpkg "ran" and then waits likewise: the
//!   `run-to-end` manager, seeing it, kills the unit's command with
//!   SIGKILL and records the result `timeout`, as the unit's deadline.
//! - `dpkg-query --show --showformat=…` with no package: `/stub/dpkg-all`
//!   (nothing if absent), and with one, `/stub/dpkg/<pkg>/status`, each row
//!   with its architecture ([`print_rows`]); `dpkg --audit`:
//!   `/stub/dpkg-audit`.
//! - PLAN Task 27 Part C2b: `apt-get download <pin>` copies the file
//!   `/stub/fetch/<pin>` names (and its `.control`) from `/stub/fetch/` into
//!   the current directory, or exits 100 if there is none; `dpkg
//!   --configure -a` is [`dpkg_configure`].
//! - Review P328: last, `apt-get` in `install` mode runs each
//!   `DPkg::Post-Invoke::=` command it was given (split at spaces, no
//!   shell; one failing exits 100), then copies each line of
//!   `/stub/apt/install.post` (another package manager after apt's exit).
//! - The P326 follow-up: after dpkg "ran", `apt-get` in `install` mode
//!   first puts each row of `/stub/apt/install.set` into `/stub/dpkg-all`
//!   in place of that package's rows (the effect set as installed).
//! - Deferred triggers (review P162-C1): after dpkg "ran", `apt-get` in
//!   `install` mode copies each `<from> <to>` line of
//!   `/stub/apt/install.after` (dpkg's database after the package step,
//!   with the triggers it recorded); without `DPkg::NoTriggers=true` among
//!   its options it appends `implicit` to `/stub/dpkg-triggered`, as dpkg
//!   processing every pending trigger during the step. `dpkg --no-triggers
//!   --triggers-only <pkg>…` is [`dpkg_triggers`].
//! - dpkg's early trigger processing (review P163-C1), which
//!   `--no-triggers` does not stop: for each `<dependent> <Depends|Pre-Depends>
//!   <activator>` line of `/stub/apt/deps`, each `<activator> <trigger>`
//!   line of `/stub/apt/activates`, and each package the interest file
//!   `/var/lib/dpkg/triggers/<trigger>` names without `/noawait` (an await
//!   interest, so the activator is left triggers-awaited, which does not
//!   satisfy the dependency), `apt-get` in `install` mode appends
//!   `forced <pkg> <kind> <dependent>` to `/stub/dpkg-triggered`, as dpkg
//!   running that package's trigger during the step.
//! - Review P164-C1: `dpkg-deb --show` with the relation fields' format
//!   (`${Breaks}`…) prints `<deb>.relations`, or two empty fields if there
//!   is none; `dpkg --compare-versions <a> <op> <b>` exits with the
//!   last field of the line `<a> <op> <b> <code>` of `/stub/dpkg-compare`,
//!   or 2 if there is none, as dpkg answering (the stub does not compare
//!   versions itself).
//! - Review P164-C2: another frontend following dpkg's lock protocol. When
//!   `dpkg-query --listfiles <pkg>` runs and `/stub/other/<pkg>` exists, it
//!   tries to take `/var/lib/dpkg/lock-frontend` as apt and dpkg do (a
//!   write record lock on the whole file, not waiting); holding it, it
//!   copies the `<from> <to>` lines of `/stub/other/<pkg>` (dpkg's database
//!   as its own transaction would leave it) and appends `changed <pkg>` to
//!   `/stub/other.log`; refused, it changes nothing and appends `blocked
//!   <pkg>`. Once for each `<pkg>` (the file is then renamed `.done`).
//! - PLAN Task 27 Part D1: `dpkg-deb --show` on an archive with no
//!   `<deb>.control` (or `<deb>.relations`) beside it, a copy the backup
//!   made, reads `/stub/debs/<sha256 of its bytes>.control` (or
//!   `.relations`), as dpkg would read the archive's own control file.
//!   `dpkg-repack <pkg>` appends `<cwd> <TMPDIR>` to `/stub/repack.log`
//!   and copies the file `/stub/repack/<pkg>` names from `/stub/repack/`
//!   into its working directory, or exits 1 if there is none.
//! - Review P165-C1: `dpkg-query -L <pkg>…`, the disappearance scan's
//!   one call for every installed list, prints `/stub/dpkg/<pkg>/list` for
//!   each, or dpkg's line for a package without files if there is none
//!   (a fixture that does not care), one blank line between two, as dpkg
//!   does. It is spelled `-L` so that it is never taken for the unit
//!   check's `--listfiles <pkg>` (and never plays the other frontend).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn log(prog: &str, args: &[String]) {
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    env.sort();
    let line = serde_json::json!({"prog": prog, "args": args, "env": env});
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/stub/calls.jsonl")
    {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

/// What a system manager may hand a unit's command: another `PATH`, a
/// locale, and variables of its own.
const MANAGER_ENV: &[(&str, &str)] = &[
    ("PATH", "/opt/manager/bin:/usr/bin"),
    ("LANG", "de_DE.UTF-8"),
    ("LC_ALL", "de_DE.UTF-8"),
    ("LANGUAGE", "de"),
    ("NOTIFY_SOCKET", "/run/systemd/notify"),
    ("INVOCATION_ID", "0123456789abcdef0123456789abcdef"),
];

fn marker(unit: &str) -> String {
    format!("/stub/units/{unit}")
}

/// The unit's output file, opened as systemd's `append:` opens it: for
/// standard output and for standard error alike, of every command of the
/// unit, `ExecStopPost` included.
fn unit_output(path: &str) -> (Stdio, Stdio) {
    let open = || {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    };
    match (open(), open()) {
        (Ok(o), Ok(e)) => (Stdio::from(o), Stdio::from(e)),
        _ => (Stdio::null(), Stdio::null()),
    }
}

/// What systemd does at the end of `unit`: `ExecStopPost` in its control
/// group, with the result variables and the unit's own output file, then
/// unloading it. Its exit status goes to `/stub/post.status`, as systemd
/// would log it.
fn post(unit: &str, result: &str, code: &str, status: &str) {
    let Ok(saved) = std::fs::read_to_string(marker(unit)) else {
        return;
    };
    let mut lines = saved.lines();
    let (Some(line), Some(output)) = (lines.next(), lines.next()) else {
        return;
    };
    let _ = std::fs::create_dir_all("/proc/self");
    let _ = std::fs::write("/proc/self/cgroup", format!("0::/system.slice/{unit}\n"));
    let argv: Vec<&str> = line.split_whitespace().collect();
    let Some((program, args)) = argv.split_first() else {
        return;
    };
    let (out, err) = unit_output(output);
    let mut c = Command::new(program);
    c.args(args)
        .env_clear()
        .env("SERVICE_RESULT", result)
        .env("EXIT_CODE", code)
        .env("EXIT_STATUS", status)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    if let Ok(mut child) = c.spawn() {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open("/stub/post.status")
                    {
                        let _ = writeln!(f, "{unit} {}", st.code().unwrap_or(-1));
                    }
                    break;
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::write("/stub/blocked", unit);
                    break;
                }
            }
        }
    }
    let _ = std::fs::remove_file(marker(unit));
}

fn systemd_run(args: &[String]) -> i32 {
    let unit = args.iter().find_map(|a| a.strip_prefix("--unit="));
    let prop = |name: &str| {
        args.windows(2)
            .find_map(|w| (w[0] == "-p").then(|| w[1].strip_prefix(name)).flatten())
    };
    let output = prop("StandardOutput=append:");
    if output.is_none() || output != prop("StandardError=append:") {
        return 2;
    }
    let output = output.unwrap_or_default();
    let stop_post = prop("ExecStopPost=").map(|p| format!("{p}\n{output}\n"));
    let mode = std::fs::read_to_string("/stub/mode").unwrap_or_default();
    let (Some(unit), Some(stop_post)) = (unit, stop_post) else {
        return 2;
    };
    match mode.trim() {
        "submit-error" => 1,
        "fail-now" => {
            let _ = std::fs::write(marker(unit), stop_post);
            let _ = Command::new("/usr/bin/systemctl")
                .args(["stub-post", unit, "exit-code", "exited", "203"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            0
        }
        "run-to-end" => {
            let _ = std::fs::write(marker(unit), stop_post);
            let mut c = Command::new("/usr/bin/systemctl");
            c.args(["stub-run", unit, output]);
            c.args(args.iter().skip_while(|a| a.as_str() != "--").skip(1));
            let _ = c
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            0
        }
        "run-now" => {
            let _ = std::fs::write(marker(unit), stop_post);
            let command: Vec<&String> = args
                .iter()
                .skip_while(|a| a.as_str() != "--")
                .skip(1)
                .collect();
            if let Some((program, rest)) = command.split_first() {
                let (out, err) = unit_output(output);
                let _ = Command::new(program)
                    .args(rest)
                    .env_clear()
                    .envs(MANAGER_ENV.iter().copied())
                    .stdin(Stdio::null())
                    .stdout(out)
                    .stderr(err)
                    .status();
            }
            0
        }
        _ => {
            let _ = std::fs::write(marker(unit), stop_post);
            0
        }
    }
}

/// What `systemctl show` prints for a unit it does not know.
fn not_found(unit: &str) -> String {
    format!(
        "Id={unit}\nNames={unit}\nLoadState=not-found\nNeedDaemonReload=no\nFragmentPath=\nDropInPaths=\nSuccessAction=none\nFailureAction=none\nStartLimitAction=none\nJobTimeoutAction=none\nRequires=\nWants=\nBindsTo=\nOnFailure=\nOnSuccess=\nUpholds=\nTriggers=\n"
    )
}

/// `*` matches any run.
fn glob(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => glob(&p[1..], s) || (!s.is_empty() && glob(p, &s[1..])),
        (Some(a), Some(b)) if a == b => glob(&p[1..], &s[1..]),
        _ => false,
    }
}

fn cat(path: &str) -> i32 {
    match std::fs::read(path) {
        Ok(b) => {
            let _ = std::io::stdout().lock().write_all(&b);
            0
        }
        Err(_) => 1,
    }
}

/// The rows of `path`, each of `fields` fields with its package's
/// architecture after them: `/stub/dpkg-arch`'s (`<pkg> <arch>` lines), or
/// `amd64`, and none for a package dpkg knows only by name.
fn print_rows(path: &str, fields: usize) -> bool {
    let Ok(rows) = std::fs::read_to_string(path) else {
        return false;
    };
    let archs = std::fs::read_to_string("/stub/dpkg-arch").unwrap_or_default();
    let mut out = String::new();
    for line in rows.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        out.push_str(line);
        if f.len() == fields {
            let arch = archs
                .lines()
                .find_map(|l| l.strip_prefix(f[0])?.strip_prefix(' '))
                .unwrap_or(if f[1].is_empty() { "" } else { "amd64" });
            out.push('\t');
            out.push_str(arch);
        }
        out.push('\n');
    }
    let _ = std::io::stdout().lock().write_all(out.as_bytes());
    true
}

fn dpkg_query(args: &[String]) -> i32 {
    match args {
        [show, fmt] if show == "--show" && fmt.starts_with("--showformat=") => {
            print_rows("/stub/dpkg-all", 7);
            // Review P329-6: once, the copies of `/stub/dpkg-all.copy`, as
            // something changing while the database is read (a unit, say).
            if Path::new("/stub/dpkg-all.copy").exists() {
                copy_list("/stub/dpkg-all.copy");
                let _ = std::fs::rename("/stub/dpkg-all.copy", "/stub/dpkg-all.copy.done");
            }
            0
        }
        [show, fmt, pkg] if show == "--show" && fmt.contains("${Conffiles}") => {
            let _ = cat(&format!("/stub/dpkg/{pkg}/conffiles"));
            0
        }
        [show, fmt, pkg] if show == "--show" && fmt.starts_with("--showformat=") => {
            if print_rows(&format!("/stub/dpkg/{pkg}/status"), 3) {
                0
            } else {
                eprintln!("dpkg-query: no packages found matching {pkg}");
                1
            }
        }
        [list, pkgs @ ..] if list == "-L" && !pkgs.is_empty() => {
            let mut out = String::new();
            for (i, pkg) in pkgs.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                match std::fs::read_to_string(format!("/stub/dpkg/{pkg}/list")) {
                    Ok(l) => out.push_str(&l),
                    Err(_) => {
                        out.push_str(&format!("Package '{pkg}' does not contain any files (!)\n"));
                    }
                }
            }
            print!("{out}");
            0
        }
        [list, pkg] if list == "--listfiles" => {
            other_frontend(pkg);
            cat(&format!("/stub/dpkg/{pkg}/list"))
        }
        [cs, pkg, f] if cs == "--control-show" && f == "md5sums" => {
            cat(&format!("/stub/dpkg/{pkg}/md5sums"))
        }
        _ => 2,
    }
}

/// The registry entry of the archive `deb` by its content: `/stub/debs/<sha256>.<ext>`.
fn by_content(deb: &str, ext: &str) -> String {
    use sha2::{Digest, Sha256};
    let sum = std::fs::read(deb)
        .map(|b| {
            Sha256::digest(&b)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>()
        })
        .unwrap_or_default();
    format!("/stub/debs/{sum}.{ext}")
}

fn dpkg_deb(args: &[String]) -> i32 {
    match args {
        [show, fmt, deb] if show == "--show" && fmt.contains("${Breaks}") => {
            if cat(&format!("{deb}.relations")) != 0 && cat(&by_content(deb, "relations")) != 0 {
                println!("\t");
            }
            0
        }
        [show, fmt, deb] if show == "--show" && fmt.contains("${Version}\\t${Architecture}") => {
            let mut text = String::new();
            for p in [format!("{deb}.control"), by_content(deb, "control")] {
                if let Ok(t) = std::fs::read_to_string(&p) {
                    text = t;
                    break;
                }
            }
            let line = text.trim_end_matches('\n');
            match line.split('\t').count() {
                3 => println!("{line}"),
                2 => println!("{line}\tamd64"),
                _ => return 2,
            }
            0
        }
        [show, fmt, deb] if show == "--show" && fmt.starts_with("--showformat=") => {
            if Path::new(&format!("{deb}.control")).exists() {
                cat(&format!("{deb}.control"))
            } else {
                cat(&by_content(deb, "control"))
            }
        }
        [fs, deb] if fs == "--fsys-tarfile" => cat(deb),
        [ct, deb] if ct == "--ctrl-tarfile" => {
            if cat(&format!("{deb}.ctrl")) != 0 && cat(&by_content(deb, "ctrl")) != 0 {
                let _ = std::io::stdout().lock().write_all(&[0u8; 10240]);
            }
            0
        }
        _ => 2,
    }
}

/// Review P329: `systemctl stub-hold-lock <secs>` (spawned by the stub
/// `apt-get`): takes dpkg's frontend lock as soon as apt has released it
/// (polling for 5 s at most), applies `/stub/hold.copy`, writes
/// `/stub/held-after`, keeps the lock `secs` seconds, and writes
/// `/stub/released` once it let it go.
fn stub_hold_lock(secs: &str) -> i32 {
    let whole = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    let Ok(f) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lib/dpkg/lock-frontend")
    else {
        return 1;
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    // Review P335: `/stub/hold.spin`, it tries again at once, so it meets
    // even a brief release.
    let spin = Path::new("/stub/hold.spin").exists();
    while nix::fcntl::fcntl(&f, nix::fcntl::FcntlArg::F_SETLK(&whole)).is_err() {
        if Instant::now() >= deadline {
            return 1;
        }
        if !spin {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    copy_list("/stub/hold.copy");
    let _ = std::fs::write("/stub/held-after", "held");
    std::thread::sleep(Duration::from_secs(secs.parse().unwrap_or(0)));
    drop(f);
    let _ = std::fs::write("/stub/released", "released");
    0
}

fn systemctl(args: &[String]) -> i32 {
    match args {
        [hold, secs] if hold == "stub-hold-lock" => stub_hold_lock(secs),
        [list, legend, pager, full, plain]
            if [list, legend, pager, full, plain].map(String::as_str)
                == [
                    "list-jobs",
                    "--no-legend",
                    "--no-pager",
                    "--full",
                    "--plain",
                ] =>
        {
            if Path::new("/stub/jobs-fail").exists() {
                return 1;
            }
            print!(
                "{}",
                std::fs::read_to_string("/stub/jobs").unwrap_or_default()
            );
            0
        }
        [action, mode, dash, unit]
            if matches!(action.as_str(), "start" | "stop" | "restart")
                && mode == "--job-mode=fail"
                && dash == "--" =>
        {
            if Path::new("/stub/service-fails").exists() {
                // Review P329-7: the client failed; jobs it left, if any.
                if let Ok(j) = std::fs::read_to_string("/stub/jobs.after") {
                    let _ = std::fs::write("/stub/jobs", j);
                }
                return 1;
            }
            std::fs::write("/stub/service-changed", format!("{action} {unit}")).unwrap();
            // Review P331-1: jobs the action left running after it ended
            // (a helper it wants, unordered).
            if let Ok(j) = std::fs::read_to_string("/stub/jobs.after") {
                let _ = std::fs::write("/stub/jobs", j);
            }
            0
        }
        [show, props, dash, units @ ..]
            if show == "show" && props.starts_with("--property=") && dash == "--" =>
        {
            if Path::new("/stub/show-fails").exists() {
                return 1;
            }
            if let Some(n) = std::fs::read_to_string("/stub/show-refused-units")
                .ok()
                .and_then(|n| n.trim().parse::<u32>().ok())
                .filter(|n| *n > 0)
            {
                let _ = std::fs::write("/stub/show-refused-units", (n - 1).to_string());
                eprintln!(
                    "Failed to connect to system scope bus via local transport: Connection refused"
                );
                return 1;
            }
            let mut out = String::new();
            for (i, u) in units.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                let mut block = std::fs::read_to_string(format!("/stub/show/{u}"))
                    .unwrap_or_else(|_| not_found(u));
                // Review P329's ruling (b): `/stub/show-churn` names a unit
                // whose `After=` names a new session scope at every read.
                if std::fs::read_to_string("/stub/show-churn").is_ok_and(|c| c.trim() == u) {
                    let n = std::fs::read_to_string("/stub/show-churn.n")
                        .ok()
                        .and_then(|t| t.trim().parse::<u32>().ok())
                        .unwrap_or(0);
                    std::fs::write("/stub/show-churn.n", (n + 1).to_string()).unwrap();
                    block = block.replace("\nAfter=\n", &format!("\nAfter=session-{n}.scope\n"));
                }
                if props == "--property=Id,Names,LoadState,NeedDaemonReload,JobTimeoutAction" {
                    for line in block.lines().filter(|l| {
                        l.split_once('=').is_some_and(|(k, _)| {
                            props
                                .trim_start_matches("--property=")
                                .split(',')
                                .any(|p| p == k)
                        })
                    }) {
                        out.push_str(line);
                        out.push('\n');
                    }
                } else {
                    out.push_str(&block);
                }
                if !block.ends_with('\n') {
                    out.push('\n');
                }
                // P187: change one unit's view after its initial safety read.
                let next = format!("/stub/show-next/{u}");
                if Path::new(&next).exists() {
                    std::fs::rename(next, format!("/stub/show/{u}")).unwrap();
                }
            }
            print!("{out}");
            0
        }
        [lu, rest @ ..] if lu == "list-units" => {
            let [all, plain, legend, full, dash, patterns @ ..] = rest else {
                return 2;
            };
            if [all, plain, legend, full, dash].map(String::as_str)
                != ["--all", "--plain", "--no-legend", "--full", "--"]
            {
                return 2;
            }
            if Path::new("/stub/list-units-fails").exists() {
                return 1;
            }
            let loaded = std::fs::read_to_string("/stub/loaded").unwrap_or_default();
            for u in loaded.lines() {
                if patterns.iter().any(|p| glob(p.as_bytes(), u.as_bytes())) {
                    println!("{u} loaded active running stub");
                }
            }
            0
        }
        [show, props, unit] if show == "show" && props.starts_with("--property=") => {
            if Path::new("/stub/show-fails").exists() {
                return 1;
            }
            if let Some(n) = std::fs::read_to_string("/stub/show-refused")
                .ok()
                .and_then(|n| n.trim().parse::<u32>().ok())
                .filter(|n| *n > 0)
            {
                let _ = std::fs::write("/stub/show-refused", (n - 1).to_string());
                eprintln!(
                    "Failed to connect to system scope bus via local transport: Connection refused"
                );
                return 1;
            }
            if Path::new(&marker(unit)).exists() {
                println!("LoadState=loaded\nActiveState=active\nControlGroup=/system.slice/{unit}");
            } else {
                println!("LoadState=not-found\nActiveState=inactive\nControlGroup=");
            }
            0
        }
        [stop, unit] if stop == "stop" => {
            if !Path::new(&marker(unit)).exists() {
                return 5;
            }
            let keep = std::fs::read_to_string("/stub/stop-mode")
                .is_ok_and(|m| m.trim() == "fail-keep-loaded");
            let line = std::fs::read_to_string(marker(unit)).unwrap_or_default();
            post(unit, "success", "killed", "TERM");
            if keep {
                let _ = std::fs::write(marker(unit), line);
                return 1;
            }
            0
        }
        [cmd, unit, result, code, status] if cmd == "stub-post" => {
            post(unit, result, code, status);
            0
        }
        [cmd, unit, output, command @ ..] if cmd == "stub-run" => {
            let _ = std::fs::create_dir_all("/proc/self");
            let _ = std::fs::write("/proc/self/cgroup", format!("0::/system.slice/{unit}\n"));
            let Some((program, rest)) = command.split_first() else {
                return 2;
            };
            let (out, err) = unit_output(output);
            let Ok(mut child) = Command::new(program)
                .args(rest)
                .env_clear()
                .envs(MANAGER_ENV.iter().copied())
                .stdin(Stdio::null())
                .stdout(out)
                .stderr(err)
                .spawn()
            else {
                post(unit, "exit-code", "exited", "203");
                return 0;
            };
            // `/stub/apt/kill-step` plays the unit's deadline: the command
            // is killed (SIGKILL) and the result is `timeout`.
            let st = loop {
                if Path::new("/stub/apt/kill-step").exists() {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                match child.try_wait() {
                    Ok(Some(s)) => break Some(s),
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => break None,
                }
            };
            match st.and_then(|s| s.code()) {
                Some(0) => post(unit, "success", "exited", "0"),
                Some(n) => post(unit, "exit-code", "exited", &n.to_string()),
                None => post(unit, "timeout", "killed", "KILL"),
            }
            0
        }
        [reload] if reload == "daemon-reload" => {
            if let Ok(rd) = std::fs::read_dir("/stub/reload") {
                for e in rd.flatten() {
                    let _ = std::fs::rename(e.path(), Path::new("/stub/show").join(e.file_name()));
                }
            }
            0
        }
        _ => 2,
    }
}

/// `dpkg --configure -a`: copies each `<from> <to>` line of
/// `/stub/dpkg-configure.copy` (dpkg's database after it), prints
/// `/stub/dpkg-configure.err`, appends to `/stub/dpkg-configured`, and
/// exits with `/stub/dpkg-configure.exit` (0 if absent).
fn dpkg_configure() -> i32 {
    copy_list("/stub/dpkg-configure.copy");
    if let Ok(b) = std::fs::read("/stub/dpkg-configure.err") {
        let _ = std::io::stderr().lock().write_all(&b);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/stub/dpkg-configured")
    {
        let _ = writeln!(f, "configured");
    }
    std::fs::read_to_string("/stub/dpkg-configure.exit")
        .ok()
        .and_then(|c| c.trim().parse().ok())
        .unwrap_or(0)
}

/// Another frontend (see the module): takes dpkg's frontend lock if it
/// can, and only then changes dpkg's database.
fn other_frontend(pkg: &str) {
    let armed = format!("/stub/other/{pkg}");
    if !Path::new(&armed).exists() {
        return;
    }
    let whole = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0,
        l_len: 0,
        l_pid: 0,
    };
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lib/dpkg/lock-frontend")
        .ok()
        .filter(|f| nix::fcntl::fcntl(f, nix::fcntl::FcntlArg::F_SETLK(&whole)).is_ok());
    if held.is_some() {
        copy_list(&armed);
        append("/stub/other.log", &format!("changed {pkg}"));
    } else {
        append("/stub/other.log", &format!("blocked {pkg}"));
    }
    let _ = std::fs::rename(&armed, format!("{armed}.done"));
}

/// `dpkg --compare-versions <a> <op> <b>`: dpkg's answer as
/// `/stub/dpkg-compare` gives it.
fn dpkg_compare(args: &[String]) -> i32 {
    let [_, a, op, b] = args else {
        return 2;
    };
    let table = std::fs::read_to_string("/stub/dpkg-compare").unwrap_or_default();
    table
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            (f.len() == 4 && f[..3] == [a.as_str(), op.as_str(), b.as_str()])
                .then(|| f[3].parse().ok())
                .flatten()
        })
        .unwrap_or(2)
}

/// Copies each `<from> <to>` line of the file `list`.
fn copy_list(list: &str) {
    if let Ok(copies) = std::fs::read_to_string(list) {
        for l in copies.lines() {
            if let Some((from, to)) = l.split_once(' ') {
                let _ = std::fs::copy(from, to);
            }
        }
    }
}

/// The P326 follow-up: each `<pkg>\t…` row of `list` replaces that
/// package's rows in `/stub/dpkg-all`, or is added: dpkg's database as the
/// package step left the effect set.
fn set_rows(list: &str) {
    let Ok(rows) = std::fs::read_to_string(list) else {
        return;
    };
    let all = std::fs::read_to_string("/stub/dpkg-all").unwrap_or_default();
    let named = |l: &str| l.split('\t').next().unwrap_or_default().to_owned();
    let set: Vec<String> = rows.lines().map(named).collect();
    let mut out: String = all
        .lines()
        .filter(|l| !set.contains(&named(l)))
        .map(|l| format!("{l}\n"))
        .collect();
    for l in rows.lines() {
        out.push_str(l);
        out.push('\n');
    }
    let _ = std::fs::write("/stub/dpkg-all", out);
}

fn append(path: &str, line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// `dpkg --no-triggers --triggers-only <pkg>…`: appends the packages, as
/// one line, to `/stub/dpkg-triggered`; for its `n`-th run (1-based)
/// copies the lines of `/stub/dpkg-trigger.<n>.copy`, else of
/// `/stub/dpkg-trigger.copy` (dpkg's database after it: the recipients
/// done, and what their scripts activated); exits with
/// `/stub/dpkg-trigger.exit` (0 if absent). Anything else exits 2.
fn dpkg_triggers(args: &[String]) -> i32 {
    let [nt, to, pkgs @ ..] = args else {
        return 2;
    };
    if nt != "--no-triggers" || to != "--triggers-only" || pkgs.is_empty() {
        return 2;
    }
    append("/stub/dpkg-triggered", &pkgs.join(" "));
    // Review P335: another package manager starting to wait for dpkg's
    // frontend lock while the wrapper holds it for the trigger stage
    // (`/stub/trigger-hold`, once: how many seconds it then keeps it;
    // `/stub/hold.copy`: what it changes), as [`stub_hold_lock`].
    if let Ok(secs) = std::fs::read_to_string("/stub/trigger-hold") {
        let _ = std::fs::rename("/stub/trigger-hold", "/stub/trigger-hold.done");
        let _ = Command::new("/usr/bin/systemctl")
            .args(["stub-hold-lock", secs.trim()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    let n = std::fs::read_to_string("/stub/dpkg-triggered")
        .map(|t| {
            t.lines()
                .filter(|l| *l != "implicit" && !l.starts_with("forced "))
                .count()
        })
        .unwrap_or(0);
    let numbered = format!("/stub/dpkg-trigger.{n}.copy");
    if Path::new(&numbered).exists() {
        copy_list(&numbered);
    } else {
        copy_list("/stub/dpkg-trigger.copy");
    }
    std::fs::read_to_string("/stub/dpkg-trigger.exit")
        .ok()
        .and_then(|c| c.trim().parse().ok())
        .unwrap_or(0)
}

/// dpkg running, ahead of time and whatever `--no-triggers` says, the
/// trigger of an await-interested consumer whose activator another package
/// of the step depends or pre-depends on (see the module).
fn forced_triggers() {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let activates = read("/stub/apt/activates");
    for dep in read("/stub/apt/deps").lines() {
        let [dependent, kind, activator] = dep.split_whitespace().collect::<Vec<_>>()[..] else {
            continue;
        };
        for act in activates.lines() {
            let Some((a, trigger)) = act.split_once(' ') else {
                continue;
            };
            if a != activator {
                continue;
            }
            for who in read(&format!("/var/lib/dpkg/triggers/{trigger}")).lines() {
                if !who.ends_with("/noawait") {
                    append(
                        "/stub/dpkg-triggered",
                        &format!("forced {who} {kind} {dependent}"),
                    );
                }
            }
        }
    }
}

/// `dpkg-repack <pkg>` (see the module).
fn dpkg_repack(args: &[String]) -> i32 {
    let [pkg] = args else {
        return 2;
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let tmp = std::env::var("TMPDIR").unwrap_or_default();
    append("/stub/repack.log", &format!("{} {tmp}", cwd.display()));
    let Ok(name) = std::fs::read_to_string(format!("/stub/repack/{pkg}")) else {
        eprintln!("dpkg-repack: no such package {pkg}");
        return 1;
    };
    let name = name.trim();
    let _ = std::fs::copy(format!("/stub/repack/{name}"), name);
    0
}

fn apt_get(args: &[String]) -> i32 {
    let has = |a: &str| args.iter().any(|x| x == a);
    // `apt-get download <pkg>=<ver>` (PLAN Task 27 Part C2b), into the
    // current directory.
    if has("download") {
        let Some(pin) = args.last() else {
            return 2;
        };
        let Ok(name) = std::fs::read_to_string(format!("/stub/fetch/{pin}")) else {
            eprintln!("E: Can't find a source to download version of {pin}");
            return 100;
        };
        let name = name.trim();
        for ext in ["", ".control"] {
            let _ = std::fs::copy(format!("/stub/fetch/{name}{ext}"), format!("{name}{ext}"));
        }
        return 0;
    }
    let mode = if has("-s") {
        "simulate"
    } else if has("--version") {
        "version"
    } else if has("--download-only") {
        "download"
    } else if has("update") {
        "update"
    } else {
        "install"
    };
    if let Ok(b) = std::fs::read(format!("/stub/apt/{mode}.out")) {
        let _ = std::io::stdout().lock().write_all(&b);
    }
    if let Ok(b) = std::fs::read(format!("/stub/apt/{mode}.err")) {
        let _ = std::io::stderr().lock().write_all(&b);
    }
    if mode == "download" {
        copy_list("/stub/apt/download.copy");
    }
    // Review P329-4: in `install` mode, apt's frontend lock, held as apt
    // holds it, from before its hook to its exit (unless
    // `/stub/apt/no-lock`, as a host that turned apt's locking off); held
    // elsewhere, apt's lock error and exit 100.
    let mut _frontend = if mode == "install" && !Path::new("/stub/apt/no-lock").exists() {
        let whole = libc::flock {
            l_type: libc::F_WRLCK as libc::c_short,
            l_whence: libc::SEEK_SET as libc::c_short,
            l_start: 0,
            l_len: 0,
            l_pid: 0,
        };
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open("/var/lib/dpkg/lock-frontend")
            .ok()
            .filter(|f| nix::fcntl::fcntl(f, nix::fcntl::FcntlArg::F_SETLK(&whole)).is_ok());
        if f.is_none() {
            eprintln!(
                "E: Could not get lock /var/lib/dpkg/lock-frontend. It is held by process 4242 (other)"
            );
            return 100;
        }
        f
    } else {
        None
    };
    if mode == "install" {
        copy_list("/stub/apt/install.copy");
        let hook = args.windows(2).find_map(|w| {
            (w[0] == "-o")
                .then(|| w[1].strip_prefix("DPkg::Pre-Install-Pkgs::="))
                .flatten()
        });
        if let Some(hook) = hook {
            let argv: Vec<&str> = hook.split(' ').collect();
            let run = |input: &str| {
                let input = std::fs::File::open(input)
                    .map(Stdio::from)
                    .unwrap_or_else(|_| Stdio::null());
                let code = Command::new(argv[0])
                    .args(&argv[1..])
                    .stdin(input)
                    .status()
                    .ok()
                    .and_then(|s| s.code());
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("/stub/apt/hook.status")
                {
                    let _ = writeln!(f, "{}", code.unwrap_or(-1));
                }
                code == Some(0)
            };
            let mut ok = run("/stub/apt/hook.in");
            // As apt running its hooks again for a second dpkg run.
            if Path::new("/stub/apt/hook.repeat").exists() {
                ok &= run("/stub/apt/hook2.in");
            }
            if !ok {
                eprintln!("E: Sub-process {hook} returned an error code (1)");
                eprintln!("E: Failure running script {hook}");
                return 100;
            }
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/stub/apt/dpkg-ran")
        {
            let _ = writeln!(f, "dpkg");
        }
        if let Ok(list) = std::fs::read_to_string("/stub/apt/real-dpkg") {
            let ran = Command::new("/usr/bin/dpkg")
                .args(list.lines())
                .env("DPKG_FRONTEND_LOCKED", "1")
                .stdin(Stdio::null())
                .status();
            if !ran.is_ok_and(|s| s.success()) {
                eprintln!("E: Sub-process /usr/bin/dpkg returned an error code (1)");
                return 100;
            }
        }
        // dpkg's database after it: the installed rows of
        // `/stub/apt/install.set` first, then triggers recorded, or,
        // without `NoTriggers`, run during the step.
        set_rows("/stub/apt/install.set");
        copy_list("/stub/apt/install.after");
        forced_triggers();
        if !args
            .windows(2)
            .any(|w| w[0] == "-o" && w[1] == "DPkg::NoTriggers=true")
        {
            append("/stub/dpkg-triggered", "implicit");
        }
        // As the unit's deadline arriving during dpkg: the stub manager
        // kills the step.
        if Path::new("/stub/apt/install.kill").exists() {
            let _ = std::fs::write("/stub/apt/kill-step", "");
        }
        if Path::new("/stub/apt/install.hang").exists()
            || Path::new("/stub/apt/install.kill").exists()
        {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !Path::new("/stub/apt/install.go").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // Review P328: apt's `DPkg::Post-Invoke` after its last dpkg call,
        // as apt runs it (without a shell here, split at spaces); a failing
        // one fails apt. Then `/stub/apt/install.post`'s copies, as another
        // package manager between apt's exit and the wrapper's lock.
        let post: Vec<&str> = args
            .windows(2)
            .filter_map(|w| {
                (w[0] == "-o")
                    .then(|| w[1].strip_prefix("DPkg::Post-Invoke::="))
                    .flatten()
            })
            .collect();
        // Review P329-3: `/stub/apt/post-invoke.skip` runs none (a host
        // hook before ours failed, say), and `/stub/apt/post-invoke.fail`
        // fails apt as that would.
        if Path::new("/stub/apt/post-invoke.fail").exists() {
            eprintln!("E: Problem executing scripts DPkg::Post-Invoke 'host hook'");
            return 100;
        }
        let post = if Path::new("/stub/apt/post-invoke.skip").exists() {
            Vec::new()
        } else {
            post
        };
        for cmd in post {
            let argv: Vec<&str> = cmd.split(' ').collect();
            let ok = Command::new(argv[0])
                .args(&argv[1..])
                .stdin(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            append("/stub/apt/post-invoke.log", cmd);
            if !ok {
                eprintln!("E: Problem executing scripts DPkg::Post-Invoke '{cmd}'");
                return 100;
            }
        }
        copy_list("/stub/apt/install.post");
        // Review P329: another package manager taking dpkg's frontend lock
        // as apt releases it (`/stub/apt/hold-after`: how many seconds it
        // keeps it; `/stub/hold.copy`: what it changes). apt lets its lock
        // go first and exits only once the other holds it (a positive
        // number of seconds) or has already released it (0), so the step
        // meets it either way.
        if let Ok(secs) = std::fs::read_to_string("/stub/apt/hold-after") {
            drop(_frontend.take());
            let secs = secs.trim().to_owned();
            let _ = Command::new("/usr/bin/systemctl")
                .args(["stub-hold-lock", &secs])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let marker = if secs == "0" {
                "/stub/released"
            } else {
                "/stub/held-after"
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            while !Path::new(marker).exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    std::fs::read_to_string(format!("/stub/apt/{mode}.exit"))
        .ok()
        .and_then(|c| c.trim().parse().ok())
        .unwrap_or(0)
}

// D2b fixtures are data files, never a shell or a real package manager.
fn npm_install(args: &[String]) -> i32 {
    let user = args.iter().find_map(|a| a.strip_prefix("--userconfig="));
    let global = args.iter().find_map(|a| a.strip_prefix("--globalconfig="));
    if user.is_some() && user == global {
        eprintln!("double-loading npm config as global");
        return 1;
    }
    if Path::new("/stub/npm/fail").exists() {
        return 1;
    }
    if Path::new("/stub/npm/no-install").exists() {
        return 0;
    }
    let spec = args.last().unwrap();
    let (package, version) = spec.rsplit_once('@').unwrap();
    let dir = format!("/usr/local/lib/node_modules/{package}");
    std::fs::create_dir_all(&dir).unwrap();
    let version = std::fs::read_to_string("/stub/npm/version").unwrap_or(version.into());
    std::fs::write(
        format!("{dir}/package.json"),
        serde_json::json!({"name":package,"version":version}).to_string(),
    )
    .unwrap();
    let bins = std::fs::read_to_string("/stub/npm/bins").unwrap_or_default();
    for bin in bins.lines() {
        let p = format!("/usr/local/bin/{bin}");
        let _ = std::fs::remove_file(&p);
        std::os::unix::fs::symlink(format!("../lib/node_modules/{package}/cli.js"), p).unwrap();
    }
    0
}
fn image_key(s: &str) -> String {
    if ud_root_proto::kinds::image_id_ok(s) {
        s.into()
    } else {
        ud_root_proto::kinds::canonical_image_reference(s).expect("fake image reference")
    }
}
fn image_map() -> serde_json::Value {
    let v: serde_json::Value = std::fs::read("/stub/docker/images.json")
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(serde_json::json!({}));
    serde_json::Value::Object(
        v.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (image_key(k), v.clone()))
            .collect(),
    )
}
fn docker(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().skip(2).map(String::as_str).collect();
    if Path::new("/stub/docker/fail").exists() {
        return 1;
    }
    let action = a.iter().position(|s| *s == "-f").and_then(|i| a.get(i + 2));
    let mode = if a == ["compose", "version", "--short"] {
        "version"
    } else if a.first() == Some(&"compose") && action == Some(&"config") {
        if a.contains(&"--no-env-resolution") {
            "env"
        } else {
            "config"
        }
    } else if a.first() == Some(&"compose") && action == Some(&"ps") {
        "ps"
    } else if a.first() == Some(&"inspect") {
        "inspect"
    } else if a.first() == Some(&"compose") && action == Some(&"pull") {
        "pull"
    } else if a.first() == Some(&"compose") && action == Some(&"up") {
        "up"
    } else if a.starts_with(&["image", "tag"]) {
        let path = "/stub/docker/images.json";
        let mut v = image_map();
        v[image_key(a[3])] = a[2].into();
        std::fs::write(path, v.to_string()).unwrap();
        return 0;
    } else if a.starts_with(&["image", "rm"]) {
        let path = "/stub/docker/images.json";
        let mut v = image_map();
        v.as_object_mut().unwrap().remove(&image_key(a[2]));
        std::fs::write(path, v.to_string()).unwrap();
        return 0;
    } else if a.starts_with(&["image", "inspect"]) {
        if a[2].starts_with("sha256:") {
            let size = std::fs::read_to_string("/stub/docker/image-size")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1024);
            println!("{}", serde_json::json!([{"Id":a[2], "Size":size}]));
            return 0;
        }
        let v = image_map();
        if v[image_key(a[2])].is_null() {
            return 1;
        }
        let id = v[image_key(a[2])].clone();
        // The repository digests Docker records, by image id (PLAN Task 28
        // review P225-C1).
        let digests: serde_json::Value = std::fs::read("/stub/docker/repo-digests.json")
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(serde_json::json!({}));
        let mut entry = serde_json::json!({ "Id": id });
        if let Some(d) = id
            .as_str()
            .map(|i| digests[i].clone())
            .filter(|d| !d.is_null())
        {
            entry["RepoDigests"] = d;
        }
        println!("{}", serde_json::json!([entry]));
        return 0;
    } else {
        return 2;
    };
    if mode == "up" {
        // P178: --no-deps does NOT protect orphans from Compose's dotenv
        // control. The explicit Boolean flag takes precedence, as in v2.33.1.
        let env_file = a.windows(2).find(|w| w[0] == "--env-file").map(|w| w[1]);
        let env = env_file
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let mut remove = false;
        for line in env.lines() {
            let line = line.trim().strip_prefix("export ").unwrap_or(line.trim());
            if let Some((key, value)) = line.split_once('=')
                && key.trim() == "COMPOSE_REMOVE_ORPHANS"
            {
                remove = matches!(
                    value.trim().trim_matches(['\'', '"']),
                    "true" | "True" | "TRUE" | "1" | "t" | "T"
                );
            }
        }
        for arg in &a {
            match *arg {
                "--remove-orphans" | "--remove-orphans=true" => remove = true,
                "--remove-orphans=false" => remove = false,
                _ => (),
            }
        }
        if remove {
            let _ = std::fs::remove_file("/stub/docker/orphan.json");
        }
        for name in ["ps", "inspect"] {
            let p = format!("/stub/docker/{name}.after");
            if Path::new(&p).exists() {
                std::fs::copy(p, format!("/stub/docker/{name}.out")).unwrap();
            }
        }
    }
    if mode == "inspect"
        && let Ok(bytes) = std::fs::read("/stub/docker/containers.json")
    {
        let map: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        println!("{}", serde_json::json!([map[*a.last().unwrap()]]));
    } else {
        let _ = cat(&format!("/stub/docker/{mode}.out"));
    }
    std::fs::read_to_string(format!("/stub/docker/{mode}.exit"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

fn main() {
    let mut argv = std::env::args();
    let argv0 = argv.next().unwrap_or_default();
    let args: Vec<String> = argv.collect();
    let prog = Path::new(&argv0)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !(prog == "systemctl"
        && args
            .first()
            .is_some_and(|a| a == "stub-post" || a == "stub-run"))
    {
        log(&prog, &args);
    }
    let code = match prog.as_str() {
        "systemd-run" => systemd_run(&args),
        "systemctl" => systemctl(&args),
        "dpkg-query" => dpkg_query(&args),
        "dpkg-deb" => dpkg_deb(&args),
        "apt-get" => apt_get(&args),
        "node" => npm_install(&args),
        "docker" => docker(&args),
        "dpkg-repack" => dpkg_repack(&args),
        "dpkg" if args == ["--print-architecture"] => {
            println!("amd64");
            0
        }
        "dpkg" if args == ["--audit"] => {
            let _ = cat("/stub/dpkg-audit");
            0
        }
        "dpkg" if args.first().is_some_and(|a| a == "--compare-versions") => dpkg_compare(&args),
        "dpkg" if args.last().is_some_and(|a| a == "-a") => dpkg_configure(),
        "dpkg" if args.iter().any(|a| a == "--triggers-only") => dpkg_triggers(&args),
        // Prints its arguments, so the action's output can be told apart.
        "true" => {
            println!("{}", args.join(" "));
            0
        }
        _ => 2,
    };
    std::process::exit(code);
}
