#!/bin/sh
# Construye un .deb Linux en dist/. Es empaquetado binario simple; no instala
# PipeWire/portal. En Wayland el portal pide el permiso de captura al usuario.
set -eu
cd "$(dirname "$0")/.."

command -v dpkg-deb >/dev/null 2>&1 || { printf '%s\n' 'Falta dpkg-deb.' >&2; exit 2; }
command -v flock >/dev/null 2>&1 || { printf '%s\n' 'Falta flock.' >&2; exit 2; }
mkdir -p dist
exec 8>dist/.package-linux.lock
flock -n 8 || { printf '%s\n' 'Ya hay otro empaquetado en curso.' >&2; exit 75; }
command -v readelf >/dev/null 2>&1 || { printf '%s\n' 'Falta readelf (binutils).' >&2; exit 2; }
TARGET=$(rustc -vV | sed -n 's/^host: //p')
case "$TARGET" in
    x86_64-unknown-linux-gnu) ARCH=amd64; MACHINE='Advanced Micro Devices X86-64' ;;
    aarch64-unknown-linux-gnu) ARCH=arm64; MACHINE=AArch64 ;;
    *) printf 'Target nativo no soportado para .deb: %s\n' "$TARGET" >&2; exit 2 ;;
esac
if [ "$(dpkg --print-architecture)" != "$ARCH" ]; then
    printf '%s\n' 'El target de Rust no coincide con la arquitectura nativa de Debian.' >&2
    exit 2
fi
scripts/check-linux-deps.sh
# Usa el binario del target explícito, no target/release de otro build.
BUILD_DIR="$PWD/target/package-linux"
cargo build --locked --release --target "$TARGET" --target-dir "$BUILD_DIR"
BIN="$BUILD_DIR/$TARGET/release/midulive"
if ! HEADER=$(LC_ALL=C readelf -h "$BIN"); then
    printf '%s\n' 'No se pudo leer la cabecera ELF del binario.' >&2
    exit 2
fi
MACHINE_FOUND=$(printf '%s\n' "$HEADER" | sed -n 's/^[[:space:]]*Machine:[[:space:]]*//p')
if [ "$MACHINE_FOUND" != "$MACHINE" ]; then
    printf 'ELF de arquitectura inesperada: %s (se esperaba %s).\n' "$MACHINE_FOUND" "$MACHINE" >&2
    exit 2
fi
TYPE=$(printf '%s\n' "$HEADER" | awk '$1 == "Type:" {print $2}')
ENTRY=$(printf '%s\n' "$HEADER" | awk '$1 == "Entry" && $2 == "point" {print $4}')
if ! printf '%s\n' "$HEADER" | grep -q 'Class:[[:space:]]*ELF64' ||
   ! printf '%s\n' "$HEADER" | grep -q 'Data:.*little endian' ||
   ! printf '%s\n' "$TYPE" | grep -Eq '^(EXEC|DYN)$' ||
   ! printf '%s\n' "$ENTRY" | grep -Eq '^0x[[:xdigit:]]*[1-9a-fA-F][[:xdigit:]]*$'; then
    printf '%s\n' 'El archivo no es un ejecutable ELF nativo con punto de entrada.' >&2
    exit 2
fi

# GNU readelf can report truncated segments on stderr while returning zero.
# Require a readable program table and reject its structural diagnostics.
if ! PROGRAM_HEADERS=$(LC_ALL=C readelf -W -l "$BIN" 2>&1) ||
   printf '%s\n' "$PROGRAM_HEADERS" | grep -q '^readelf: Error:' ||
   ! printf '%s\n' "$PROGRAM_HEADERS" | grep -Eq '^[[:space:]]*LOAD[[:space:]]'; then
    printf '%s\n' 'El archivo ELF no contiene segmentos cargables íntegros.' >&2
    exit 2
fi

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# Cargo's inherited binary name is still midulive; do not distribute it
# with upstream branding. This package is an AetherCast development preview.
PKG=aethercast
DESKTOP_ID=app.liliumlabs.AetherCast
STAGE=$(mktemp -d dist/.deb-build.XXXXXXXX)
trap 'rm -rf -- "$STAGE"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ROOT="$STAGE/root"
DEB="${PKG}_${VERSION}_${ARCH}.deb"
mkdir -p "$ROOT/usr/bin" "$ROOT/usr/share/applications" "$ROOT/usr/share/doc/$PKG" \
    "$ROOT/usr/share/icons/hicolor/scalable/apps" "$ROOT/DEBIAN"
install -m 0755 "$BIN" "$ROOT/usr/bin/$PKG"
install -m 0644 resources/brand/aethercast-mark.svg \
    "$ROOT/usr/share/icons/hicolor/scalable/apps/$PKG.svg"
cp THIRD_PARTY_LICENSES.md LICENSE NOTICE.md TRADEMARKS.md assets/SELFIE_SEGMENTER.md "$ROOT/usr/share/doc/$PKG/"

cat > "$ROOT/usr/share/applications/$DESKTOP_ID.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=AetherCast (Development Preview)
Comment=Live streaming studio
Exec=aethercast
Icon=aethercast
Terminal=false
Categories=AudioVideo;Video;
EOF

INSTALLED_SIZE=$(du -sk "$ROOT" | cut -f1)
# `dpkg-shlibdeps` calcula versiones mínimas de las bibliotecas enlazadas.
# Vulkan/X11/Wayland/Pulse se cargan dinámicamente o sólo se usan en algunos
# backends, así que se mantienen explícitos aunque no aparezcan como NEEDED.
DEPENDS="libasound2, libgtk-3-0, libpipewire-0.3-0, libpulse0, libstdc++6, libvulkan1, libwayland-client0, libwebkit2gtk-4.1-0, libx11-6, libxcb1, libxkbcommon0, libxkbcommon-x11-0"
if command -v dpkg-shlibdeps >/dev/null 2>&1; then
	SHLIB_ROOT="$STAGE/shlibdeps"
	mkdir -p "$SHLIB_ROOT/debian"
	printf 'Source: %s\nPackage: %s\n' "$PKG" "$PKG" > "$SHLIB_ROOT/debian/control"
	if SHLIBS=$(cd "$SHLIB_ROOT" && dpkg-shlibdeps -O "$BIN" 2>/dev/null); then
		# Retain the dynamic backend dependencies alongside detected versions.
		case "$SHLIBS" in
		    shlibs:Depends=?*) DEPENDS="${SHLIBS#shlibs:Depends=}, $DEPENDS" ;;
		esac
	fi
	rm -rf "$SHLIB_ROOT"
fi
cat > "$ROOT/DEBIAN/control" <<EOF
Package: $PKG
Version: $VERSION
Section: video
Priority: optional
Architecture: $ARCH
Installed-Size: $INSTALLED_SIZE
Maintainer: Lilium Labs <81217515+LiliumFra@users.noreply.github.com>
Depends: $DEPENDS
Recommends: xdg-desktop-portal, pipewire, wireplumber, ffmpeg
Description: AetherCast development preview for Linux
 AetherCast composes scenes, streams to RTMP destinations and records locally.
 Based on Midulive by midudev (https://github.com/midudev/midulive).
 Linux Wayland capture uses xdg-desktop-portal/PipeWire; X11 uses direct capture.
EOF

dpkg-deb --build --root-owner-group "$ROOT" "$STAGE/$DEB"
(cd "$STAGE" && sha256sum "$DEB" > "$DEB.sha256")
# Both inputs are complete before either final name changes, on one filesystem.
mv -f -- "$STAGE/$DEB" "dist/$DEB"
mv -f -- "$STAGE/$DEB.sha256" "dist/$DEB.sha256"
echo "Listo: dist/$DEB"
