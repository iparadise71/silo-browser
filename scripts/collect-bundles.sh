#!/usr/bin/env bash
# Copia los instaladores que dejó `tauri build` a una carpeta, con nombres fijos y sin espacios:
#   Silo-Browser-universal.dmg, -amd64.deb, -x86_64.AppImage, -x64-setup.exe…
# Sin versión en el nombre, los enlaces del README (releases/latest/download/<archivo>)
# siempre descargan la última versión.
#
#   bash scripts/collect-bundles.sh <carpeta-destino>
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=${1:?Uso: collect-bundles.sh <carpeta-destino>}
mkdir -p "$OUT"
shopt -s nullglob
n=0
for f in src-tauri/target/release/bundle/*/* src-tauri/target/*/release/bundle/*/*; do
  case "$f" in *.dmg | *.deb | *.AppImage | *-setup.exe) ;; *) continue ;; esac
  base=$(basename "$f")
  # «Silo Browser_0.2.0_universal.dmg» → «Silo-Browser-universal.dmg».
  rest=${base#Silo Browser_*_}
  name="Silo-Browser-$rest"
  cp "$f" "$OUT/$name"
  echo "$OUT/$name"
  n=$((n + 1))
done
[ "$n" -gt 0 ] || { echo "No hay instaladores en src-tauri/target" >&2; exit 1; }
