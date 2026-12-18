FROM rust:1.99.0 AS rust
FROM node:26.8.2-bookworm-slim AS node

FROM ubuntu:22.04
ARG TARGETARCH
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        build-essential pkg-config cmake clang libclang-dev curl ca-certificates file git xz-utils \
        python3 dpkg-dev rpm libarchive-tools \
        libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev \
        libfontconfig1-dev libfreetype6-dev libdbus-1-dev libasound2-dev \
        libgtk-3-dev libglib2.0-dev-bin librsvg2-common \
    && rm -rf /var/lib/apt/lists/*

COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=node /usr/local/bin/node /usr/local/bin/node
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN rustup component add rustfmt clippy

RUN set -eu; \
    case "$TARGETARCH" in arm64) zig=aarch64-linux ;; amd64) zig=x86_64-linux ;; *) exit 1 ;; esac; \
    curl -fsSL https://ziglang.org/download/index.json -o /tmp/zig-index.json; \
    python3 -c 'import json,sys; a=json.load(open("/tmp/zig-index.json"))["0.16.0"][sys.argv[1]]; print(a["tarball"]); print(a["shasum"])' "$zig" > /tmp/zig-asset; \
    curl -fsSL "$(sed -n 1p /tmp/zig-asset)" -o /tmp/zig.tar.xz; \
    echo "$(sed -n 2p /tmp/zig-asset)  /tmp/zig.tar.xz" | sha256sum -c; \
    mkdir -p /opt/backend-tools/zig-0.16.0; \
    tar -xf /tmp/zig.tar.xz --strip-components=1 -C /opt/backend-tools/zig-0.16.0; \
    rm /tmp/zig.tar.xz /tmp/zig-index.json /tmp/zig-asset
RUN cargo install --locked --root /opt/backend-tools cargo-zigbuild --version =0.23.4 \
    && cargo install --locked cargo-nextest@0.9.146 \
    && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

RUN --mount=type=bind,from=source,target=/work \
    cargo fetch --locked --manifest-path /work/desktop/Cargo.toml \
    && cargo fetch --locked --manifest-path /work/backend/Cargo.toml

ENV XDG_CACHE_HOME=/opt/cache LDAI_RUNTIME_FILE=/opt/appimage/runtime
COPY clear-appimage-magic.sh /usr/local/bin/clear-appimage-magic
RUN set -eu; \
    case "$TARGETARCH" in \
        arm64) tools=aarch64; \
            apprun=072f17c0895a85c490282fe5395c5007e5fc75da727e553b3b8fb680feb11578; \
            linuxdeploy=556ab80baa98e600aa80f0dcedfb70bca0e1ce7e9f147fb345be3fcc3e91b2b1; \
            plugin=83c292149274965a865dcd44c135cfca8ba28c6b7de3eb628d4b8b5f248af17c; \
            appimagetool=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158; \
            runtime=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;; \
        amd64) tools=x86_64; \
            apprun=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f; \
            linuxdeploy=36a2d7e274d12e1050d0e9ecfe11d339ed54720b2bec464c286d53f8b07f5c62; \
            plugin=992d502a248e14ab185448ddf6f6e7d25558cb84d4623c354c3af350c25fccb3; \
            appimagetool=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0; \
            runtime=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;; \
        *) exit 1 ;; \
    esac; \
    cache=/opt/cache/tauri; mkdir -p "$cache" /opt/appimagetool /opt/appimage; \
    fetch() { curl -fsSL -o "$2" "$1"; echo "$3  $2" | sha256sum -c; chmod 0755 "$2"; }; \
    fetch "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-$tools" "$cache/AppRun-$tools" "$apprun"; \
    fetch "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-$tools.AppImage" "$cache/linuxdeploy-07333c6-$tools.AppImage" "$linuxdeploy"; \
    fetch "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/1-alpha-20250213-1/linuxdeploy-plugin-appimage-$tools.AppImage" "$cache/linuxdeploy-plugin-appimage.AppImage" "$plugin"; \
    fetch "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$tools.AppImage" "/opt/appimagetool/appimagetool.AppImage" "$appimagetool"; \
    fetch "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$tools" /opt/appimage/runtime "$runtime"; \
    clear-appimage-magic "$cache/linuxdeploy-07333c6-$tools.AppImage" "$cache/linuxdeploy-plugin-appimage.AppImage" /opt/appimagetool/appimagetool.AppImage; \
    chmod -R a+rwX /opt/cache
