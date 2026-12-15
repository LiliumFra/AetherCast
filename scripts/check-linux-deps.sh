#!/usr/bin/env bash
# Diagnose native SDK prerequisites before Cargo compiles the Linux integration.
set -euo pipefail
if [[ $(uname -s) != Linux ]]; then
    printf 'This check is for native Linux builds.\n' >&2
    exit 2
fi
if ! command -v pkg-config >/dev/null 2>&1; then
    printf 'Missing pkg-config; install it before checking the native SDKs.\n' >&2
    exit 2
fi

required=(
  'glib-2.0 >= 2.70'
  'gtk+-3.0 >= 3.22'
  'webkit2gtk-4.1 >= 2.40'
  'libpipewire-0.3 >= 0.3'
  'libspa-0.2 >= 0.2'
  'alsa'
)
missing=0
for pkg in "${required[@]}"; do
    if pkg-config --exists "$pkg"; then
        printf 'OK: %s\n' "$pkg"
    else
        printf 'Missing or older native SDK: %s\n' "$pkg" >&2
        missing=1
    fi
done
if ! pkg-config --exists libavcodec libavutil; then
    printf 'Optional: libavcodec/libavutil headers not found; the VA-API build path is unavailable.\n'
fi
if ((missing)); then
    printf 'Use the development packages for your distribution, then rerun this check.\n' >&2
    exit 1
fi
printf 'Native library probes passed. Run cargo check --locked next; this is not a build or a runtime test.\n'
