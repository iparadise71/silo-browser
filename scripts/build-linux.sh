#!/usr/bin/env bash
# Compila los paquetes de Linux (.deb y AppImage) en un contenedor Ubuntu 22.04, desde macOS o Linux.
#
#   bash scripts/build-linux.sh            # arquitectura de la máquina (arm64 en Apple Silicon)
#   ARCH=amd64 bash scripts/build-linux.sh # x86_64 (emulado en Apple Silicon: bastante más lento)
#
# Deja los paquetes en release/linux-<arch>/. Usa docker o podman. Ubuntu 22.04 da un glibc
# antiguo, así que los paquetes corren en Ubuntu 22.04+ y Debian 12+.
set -euo pipefail
cd "$(dirname "$0")/.."

ENGINE=${ENGINE:-$(command -v docker || command -v podman)}
ARCH=${ARCH:-$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/')}
OUT="release/linux-$ARCH"
mkdir -p "$OUT"

# El código entra por tar (sin node_modules ni target de macOS); las cachés de cargo se reutilizan.
# En macOS, sin los metadatos `._*` de Apple: Tauri intenta leerlos como capacidades.
TAR_FLAGS=()
[ "$(uname)" = Darwin ] && export COPYFILE_DISABLE=1 && TAR_FLAGS=(--no-mac-metadata)
tar "${TAR_FLAGS[@]}" --exclude=node_modules --exclude=src-tauri/target --exclude=release --exclude=dist --exclude=.git -c . |
  "$ENGINE" run --rm -i --platform "linux/$ARCH" \
    --security-opt label=disable \
    -v "$PWD/$OUT:/out" \
    -v "silo-cargo-$ARCH:/root/.cargo" \
    -v "silo-rustup-$ARCH:/root/.rustup" \
    -v "silo-target-$ARCH:/target" \
    ubuntu:22.04 bash -c '
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive CARGO_TARGET_DIR=/target APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=true
step() { printf "\n=== %s ===\n" "$*"; }
step "Paquetes del sistema"
apt-get update -qq
apt-get install -y -qq --no-install-recommends build-essential curl wget file ca-certificates xz-utils pkg-config \
  libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf >/dev/null
step "Node 22 y Rust"
NA=$(uname -m | sed "s/x86_64/x64/;s/aarch64/arm64/")
curl -fsSL "https://nodejs.org/dist/v22.21.1/node-v22.21.1-linux-$NA.tar.xz" | tar -xJ -C /usr/local --strip-components=1
[ -x /root/.cargo/bin/rustup ] || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
. /root/.cargo/env
rustup default stable >/dev/null 2>&1
node -v && cargo -V
mkdir /app && tar -x -C /app && cd /app
step "npm ci";     npm ci --no-audit --no-fund 2>&1 | tail -1
step "tests";      npm test 2>&1 | tail -3; npm run -s test:rust > /tmp/rust-tests.log 2>&1 || { tail -40 /tmp/rust-tests.log; exit 1; }
grep "test result" /tmp/rust-tests.log
step "paquetes";   chmod -R u+w /target/release/bundle 2>/dev/null || true; rm -rf /target/release/bundle
                   npx tauri build --bundles deb,appimage > /tmp/build.log 2>&1 || { tail -40 /tmp/build.log; exit 1; }
grep -A3 "Finished" /tmp/build.log | tail -4
for f in /target/release/bundle/deb/*.deb /target/release/bundle/appimage/*.AppImage; do
  b=$(basename "$f"); cp "$f" "/out/Silo-Browser-${b#Silo Browser_*_}"
done
step "deb";        dpkg-deb -I /out/*.deb | grep -E "Package|Version|Architecture|Depends"
ls -la /out
'
