//! The root wrapper (DESIGN 14.4 §2). See the library for what it does.

fn main() {
    std::process::exit(ud_root::run(std::env::args_os().collect()));
}
