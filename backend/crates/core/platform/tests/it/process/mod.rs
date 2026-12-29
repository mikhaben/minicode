mod command;
mod guard;
mod login_env;
#[allow(
    clippy::module_inception,
    reason = "tests are named <area>::<file>::<case>, and this file covers guarded processes as a whole"
)]
mod process;
mod tty;
