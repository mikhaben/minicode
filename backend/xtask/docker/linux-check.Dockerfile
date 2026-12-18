# The image for `cargo xtask linux-check`. Building it is the check's only network use: it pulls
# rust:1.99.0, the exact toolchain rust-toolchain.toml pins (`rust:1.99` moves to newer patches,
# and the offline run would then need the network to fetch 1.99.0), adds the components
# rust-toolchain.toml names, and installs a pinned cargo-nextest.
FROM rust:1.99.0

RUN rustup component add rustfmt clippy \
    && cargo install --locked cargo-nextest@0.9.146
