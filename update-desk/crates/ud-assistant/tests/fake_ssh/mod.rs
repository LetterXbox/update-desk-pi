//! A fake `ssh` for tests that need the real `SshTransport`: it answers
//! the compatibility check and runs the remote command on this machine.

/// `ssh -G` as OpenSSH 10.0 prints it for the fixed options, with the
/// control options the argv gives (as `ud-adapters`' ssh tests answer it).
fn g_answer() -> String {
    let g = "user probe\nhostname probe.invalid\nport 22\nbatchmode yes\ncontrolmaster false\nclearallforwardings yes\nidentitiesonly yes\npermitlocalcommand no\nstricthostkeychecking true\nidentityagent none\nglobalknownhostsfile none\nuserknownhostsfile /nonexistent/update-desk-compat/known_hosts\nforwardagent no\nconnecttimeout 8\nidentityfile /nonexistent/update-desk-compat/identity\n";
    format!(
        "cm=false; cp=; pc=; ex=; for a in \"$@\"; do case \"$a\" in ControlMaster=yes) cm=true;; \
         ControlPath=none) ;; ControlPath=*) cp=\"${{a#ControlPath=}}\";; \
         ProxyCommand=none) ;; ProxyCommand=*) pc=\"${{a#ProxyCommand=}}\";; \
         ControlPersist=*|ServerAliveInterval=*|ServerAliveCountMax=*) ex=\"$ex $a\";; esac; done; \
         printf '%s' '{g}' | sed \"s/^controlmaster false$/controlmaster $cm/\"; \
         [ -n \"$cp\" ] && echo \"controlpath $cp\"; \
         [ -n \"$pc\" ] && echo \"proxycommand $pc\"; \
         for e in $ex; do echo \"$(echo \"${{e%%=*}}\" | tr A-Z a-z) ${{e#*=}}\"; done; true"
    )
}

/// A fake `ssh` that answers the compatibility check and runs the remote
/// command here, so the real `SshTransport` reaches the real helper.
pub fn running_ssh(bin: &std::path::Path) {
    let p = bin.join("ssh");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nif [ \"$3\" = \"-G\" ]; then\n{}\nexit 0\nfi\neval \"remote=\\${{$#}}\"\nexec /bin/sh -c \"$remote\"\n",
            g_answer()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &p,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
    )
    .unwrap();
}

/// The workspace's own `ud-read-helper`: `UD_READ_HELPER`, or the one
/// built beside this test.
pub fn helper_program() -> Vec<u8> {
    if let Some(p) = std::env::var_os("UD_READ_HELPER") {
        return std::fs::read(&p).unwrap_or_else(|_| panic!("UD_READ_HELPER cannot be read"));
    }
    let exe = std::env::current_exe().unwrap();
    let p = exe
        .parent()
        .and_then(std::path::Path::parent)
        .unwrap()
        .join("ud-read-helper");
    std::fs::read(&p).unwrap_or_else(|_| {
        panic!("the workspace's ud-read-helper is missing: build the workspace's tests (`cargo test --workspace`)")
    })
}
