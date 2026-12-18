ARG BASE
FROM node:26.8.2-bookworm-slim AS node

FROM ${BASE}
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY package /tmp/package
COPY linux.json sonames.sh /tmp/check/
RUN set -eu; \
    if command -v apt-get >/dev/null; then \
        apt-get update; \
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends /tmp/package/*.deb; \
    else \
        dnf install -y --setopt=install_weak_deps=False /tmp/package/*.rpm; \
    fi; \
    sh /tmp/check/sonames.sh /tmp/check/linux.json; \
    if [ ! -s /etc/ssl/certs/ca-certificates.crt ] && [ ! -s /etc/pki/tls/certs/ca-bundle.crt ]; then \
        echo "certificates: the package installed, but no system CA store exists; the web client needs the ca-certificates dependency" >&2; exit 1; \
    fi; \
    echo "certificates: the system CA store exists after installing only the package"
RUN set -eu; \
    if command -v apt-get >/dev/null; then \
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends libatomic1 xvfb x11-apps x11-utils imagemagick mesa-vulkan-drivers; \
        rm -rf /var/lib/apt/lists/*; \
    else \
        dnf install -y --setopt=install_weak_deps=False libatomic xorg-x11-server-Xvfb xwd xwininfo ImageMagick mesa-vulkan-drivers; \
        dnf clean all; \
    fi; \
    useradd --create-home --uid 4242 tester
