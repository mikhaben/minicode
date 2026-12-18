ARG BASE
FROM ${BASE}
USER root
RUN set -eu; \
    apt-get update; \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        dbus weston fcitx5 fcitx5-chinese-addons fcitx5-module-xorg xdotool gnome-keyring dunst; \
    rm -rf /var/lib/apt/lists/*
USER tester
