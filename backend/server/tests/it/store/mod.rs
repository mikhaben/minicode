mod hardening;
mod schema;
#[allow(
    clippy::module_inception,
    reason = "tests are named <area>::<file>::<case>, and this file covers the store as a whole"
)]
mod store;
