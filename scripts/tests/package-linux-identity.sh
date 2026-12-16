#!/usr/bin/env bash
# Fixture only: check the real package with a native ELF, not the application.
set -euo pipefail
export LC_ALL=C
repo=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
mkdir -p bin scripts resources/brand assets
cp "$repo/scripts/package-linux.sh" scripts/
cp "$repo"/{Cargo.toml,LICENSE,NOTICE.md,TRADEMARKS.md,THIRD_PARTY_LICENSES.md} .
cp "$repo/resources/brand/aethercast-mark.svg" resources/brand/
cp "$repo/assets/SELFIE_SEGMENTER.md" assets/
cat > scripts/check-linux-deps.sh <<'WRAP'
#!/bin/sh
exit 0
WRAP
cat > bin/rustc <<'WRAP'
#!/bin/sh
case "$(dpkg --print-architecture)" in
  amd64) echo 'host: x86_64-unknown-linux-gnu' ;;
  arm64) echo 'host: aarch64-unknown-linux-gnu' ;;
  *) exit 2 ;;
esac
WRAP
cat > bin/cargo <<'WRAP'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    --target) target=$2; shift ;;
    --target-dir) dest=$2; shift ;;
  esac
  shift
done
mkdir -p "$dest/$target/release"
cp "${PACKAGE_FIXTURE_ELF:-/bin/true}" "$dest/$target/release/midulive"
WRAP
cat > bin/dpkg-shlibdeps <<'WRAP'
#!/bin/sh
printf 'shlibs:Depends=libc6 (>= 2.34)\n'
WRAP
chmod +x scripts/check-linux-deps.sh bin/*
PATH="$PWD/bin:$PATH" bash scripts/package-linux.sh
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
deb="dist/aethercast_${version}_${arch}.deb"
test -f "$deb"
(cd dist; sha256sum -c "${deb##*/}.sha256")
test "$(dpkg-deb -f "$deb" Package)" = aethercast
test "$(dpkg-deb -f "$deb" Architecture)" = "$arch"
deps=$(dpkg-deb -f "$deb" Depends)
case "$deps" in
    *'libc6 (>= 2.34)'*) ;;
    *) echo 'No se conservó la versión detectada.' >&2; exit 1 ;;
esac
for runtime in libpipewire-0.3-0 libpulse0 libvulkan1 libwayland-client0 libx11-6 libxcb1 libxkbcommon-x11-0; do
    printf '%s\n' "$deps" | grep -Eq "(^|, )${runtime}(,|$)" || {
        echo "Se perdió dependencia del runtime: $runtime" >&2
        exit 1
    }
done

dpkg-deb -x "$deb" out
test -x out/usr/bin/aethercast
test ! -e out/usr/bin/midulive
grep -Fx 'Name=AetherCast (Development Preview)' out/usr/share/applications/app.liliumlabs.AetherCast.desktop
grep -Fx 'Exec=aethercast' out/usr/share/applications/app.liliumlabs.AetherCast.desktop
grep -Fx 'Icon=aethercast' out/usr/share/applications/app.liliumlabs.AetherCast.desktop
cmp resources/brand/aethercast-mark.svg out/usr/share/icons/hicolor/scalable/apps/aethercast.svg
for notice in LICENSE NOTICE.md TRADEMARKS.md THIRD_PARTY_LICENSES.md; do
  cmp "$notice" "out/usr/share/doc/aethercast/$notice"
done

old_sha=$(sha256sum "$deb")
cp /bin/true wrong-machine
printf '\000\000' | dd of=wrong-machine bs=1 seek=18 conv=notrunc status=none
cp /bin/true relocatable
printf '\001\000' | dd of=relocatable bs=1 seek=16 conv=notrunc status=none
# Keep the ELF header and program header table but cut a loadable segment.
head -c 8192 /bin/true > truncated
for fixture in wrong-machine relocatable truncated; do
    if PATH="$PWD/bin:$PATH" PACKAGE_FIXTURE_ELF="$PWD/$fixture" \
       bash scripts/package-linux.sh >reject.log 2>&1; then
        printf 'Se aceptó un ELF inválido: %s\n' "$fixture" >&2
        exit 1
    fi
    grep -Eq '^ELF de arquitectura inesperada:|^El archivo no es un ejecutable ELF nativo|^El archivo ELF no contiene segmentos cargables íntegros' reject.log
    test "$(sha256sum "$deb")" = "$old_sha"
    (cd dist; sha256sum -c "${deb##*/}.sha256")
done
