//! The account helper (DESIGN 14.5 *As built (PLAN Task 28 Part B2)*):
//! one request on standard input, one answer on standard output, no
//! arguments. See the library.

fn main() {
    if std::env::args_os().len() != 1 {
        eprintln!("usage: ud-xfer < REQUEST (the desk's protocol, ud-xfer/1)");
        std::process::exit(1);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsFd as _;
        nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o022));
        // Standard input unbuffered (review P221-C2): what the helper polls
        // for a request's body is exactly what it has not yet read.
        let Ok(stdin) = std::io::stdin().as_fd().try_clone_to_owned() else {
            eprintln!("ud-xfer: standard input is not usable");
            std::process::exit(1);
        };
        let mut input = std::fs::File::from(stdin);
        let mut output = std::io::BufWriter::new(std::io::stdout().lock());
        std::process::exit(ud_xfer::host::serve(&mut input, &mut output));
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("ud-xfer: this build supports Linux only (PLAN Task 28 Part B2c)");
        std::process::exit(1);
    }
}
