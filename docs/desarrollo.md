# Desarrollo de Silo Browser

Guía para compilar, probar y publicar Silo Browser. Para usar la app basta con [descargarla](../README.md#descargar).

Documentación del producto en [docs/](README.md): epic, análisis, stack y mockups.

## Desarrollo

Requisitos: Node 22 o superior, [Rust](https://rustup.rs) estable y Chrome, Chromium, Brave o Edge instalado. En Linux, además, las [dependencias de Tauri](https://tauri.app/start/prerequisites/#linux) (`libwebkit2gtk-4.1-dev` y compañía).

```bash
npm install
npm run dev          # app con recarga en caliente
npm run check        # lint + tipos + tests de la interfaz y de Rust
```

| Script                      | Qué hace                                                                                      |
| --------------------------- | --------------------------------------------------------------------------------------------- |
| `npm run dev`               | App con recarga en caliente (Vite para la interfaz, `cargo` para el backend)                  |
| `npm run build`             | Compila la app sin empaquetar (`src-tauri/target/release/`)                                   |
| `npm test`                  | Tests de la interfaz (Vitest)                                                                 |
| `npm run test:rust`         | Tests del backend (`cargo test`)                                                              |
| `npm run test:chrome`       | Integración con el Chrome instalado: abre uno headless y verifica el `SingletonLock`          |
| `npm run dist:mac`          | `.dmg` universal (Apple Silicon e Intel), con firma ad-hoc                                    |
| `npm run dist:linux`        | `.deb` y AppImage de la arquitectura actual. Hay que ejecutarlo en Linux                      |
| `npm run dist:linux:docker` | Lo mismo dentro de un contenedor Ubuntu 22.04, desde macOS o Linux (`ARCH=amd64` para x86_64) |
| `npm run dist:win`          | Instalador `.exe` (NSIS). Hay que ejecutarlo en Windows                                       |
| `npm run dist:win:cross`    | El mismo instalador compilado desde macOS o Linux con `cargo-xwin` (ver abajo)                |

Los paquetes quedan en `src-tauri/target/<target>/release/bundle/`, salvo los de Docker, que van a `release/linux-<arch>/`.

**Windows desde macOS.** Requiere `brew install nsis llvm lld`, `cargo install cargo-xwin` y `rustup target add x86_64-pc-windows-msvc`, con LLVM y LLD en el `PATH`:

```bash
export PATH="$(brew --prefix llvm)/bin:$(brew --prefix lld)/bin:$PATH"
npm run dist:win:cross
```

`cargo-xwin` descarga el SDK de Windows y la CRT de MSVC la primera vez; al hacerlo aceptas la licencia de Microsoft. Los builds oficiales salen del workflow de release, que compila cada sistema en su propio runner.

**Datos de prueba.** `SILO_USER_DATA=/una/carpeta` hace que la app use esa carpeta en lugar de la real, y `SILO_SKIP_QUIT_CONFIRM=1` salta la confirmación al salir.

## Cómo funciona

```text
src-tauri/           backend en Rust
  src/model.rs       tipos de silo.json y su validación
  src/store.rs       FileStore: JSON atómico, .bak si está dañado, migración del schema 1
  src/repository.rs  perfiles, grupos y ajustes
  src/browser.rs     detección de navegadores, lanzador, estado por SingletonLock, señales
  src/service.rs     reglas: abrir, detener, eliminar, sondeo abierto/cerrado, actividad
  src/ipc.rs         canales que llama la interfaz, con validación de argumentos
  src/app.rs         ventana, menú, salida ordenada
src/
  renderer/          React + Tailwind (interfaz del mockup v4)
  shared/            tipos, constantes y filtros compartidos con la interfaz
tests/               Vitest
```

- **Abrir** ejecuta el binario con `--user-data-dir=<datos>/profiles/<id> --no-first-run --no-default-browser-check [url…]`, desacoplado de Silo (grupo de procesos propio).
- **Pestañas de inicio:** cada perfil guarda hasta 10 URLs (`tabs`) y Chrome abre una pestaña por cada una, en orden. Sin ninguna abre una nueva pestaña. Si en ese perfil Chrome está configurado en «Continuar donde lo dejaste», las pestañas de inicio se suman a las restauradas.
- **Abrir un grupo** (botón «Abrir grupo» con el grupo seleccionado, o clic derecho sobre el grupo) abre todos sus perfiles cerrados, cada uno con sus pestañas; con más de 8 pide confirmación. El mismo menú tiene «Detener».
- **Detener un perfil** (botón ■ de la tarjeta, menú «⋯ › Detener perfil», tecla `S` o «Detener N» con varios seleccionados) cierra por completo su Chrome, con todas sus ventanas, por el mismo camino que al salir.
- **Salir de Silo Browser cierra los perfiles abiertos** (`⌘Q` / `Ctrl+Q`, Salir o cerrar la ventana, también en macOS). Si hay perfiles abiertos pide confirmación; luego envía SIGTERM al PID del `SingletonLock` de cada uno para que Chrome guarde la sesión y, si alguno no termina en 6 s, lo fuerza con SIGKILL. En Windows usa `taskkill` sobre el PID del lanzamiento. Sin remote debugging ni `--enable-automation`.
- **Abierto o cerrado** se decide leyendo el `SingletonLock` de la carpeta (`<host>-<pid>`) cada 2 s, no por el PID que lanzó la app. Antes de darlo por abierto, o de cerrarlo, se comprueba que ese PID sea de verdad un navegador: si Chrome se cerró de golpe, el lock queda en el disco y su PID puede ser hoy de otro programa. Si el perfil ya está abierto, «Nueva ventana» lanza con `--new-window` y el Chrome existente la abre.
- **Datos** en `~/Library/Application Support/silo-browser/` (macOS), `~/.config/silo-browser/` (Linux) o `%APPDATA%\silo-browser\` (Windows): `silo.json` (perfiles, grupos, ajustes; `schemaVersion` 2) y `profiles/<id>/`. Al migrar desde el schema 1 (una sola página de inicio por perfil) el archivo original queda en `silo.v1.json`.
- **Identidad:** ícono Monograma S ([build/icon.svg](../build/icon.svg)) y paleta Glaciar (azul noche, acento cian; azul en tema claro). Las propuestas descartadas están en [build/icon-proposals/](../build/icon-proposals/).
- **Seguridad de la interfaz:** CSP estricta, navegación fuera de la app bloqueada, un solo comando expuesto (`silo_invoke`) con los argumentos validados en Rust, y permisos de Tauri limitados a escuchar eventos y arrastrar o maximizar la ventana.
- **Archivos privados:** la carpeta de datos y la de cada perfil quedan con permisos 700 y `silo.json` con 600 (macOS y Linux), para que otros usuarios del equipo no las lean.
- **Navegador personalizado:** solo se acepta un ejecutable con nombre de navegador Chromium y, en Windows, solo `.exe`.
- **Releases:** las acciones de GitHub están fijadas a un SHA de commit (Dependabot las actualiza), los jobs tienen permiso de solo lectura salvo el que publica, y cada release incluye `SHA256SUMS`.

## Linux

- Instala Chrome desde el `.deb` de Google o Chromium/Brave/Edge desde sus repositorios. **El Chromium de snap** (el de `apt install chromium` en Ubuntu) puede no tener permiso para escribir la carpeta de Silo Browser por el confinamiento de snap; la app lo detecta y lo avisa en Ajustes.
- La interfaz usa WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`), que el `.deb` instala como dependencia. Si la ventana queda en blanco con algunas GPU, la app ya arranca con `WEBKIT_DISABLE_DMABUF_RENDERER=1`.

## Alcance actual

Historias H1–H8 del [epic](epic.md), más grupos (con «Abrir grupo»), pestañas de inicio por perfil, selección múltiple y panel de actividad. La cuenta de Google visible en la tarjeta queda fuera por ahora.

Pendiente, fuera del código:

- **Firma y notarización de macOS.** Cargar el certificado Developer ID y las credenciales de Apple como secrets del repositorio (`APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`). Con eso desaparece el aviso de macOS.
- **Actualizaciones automáticas.** El plugin updater de Tauri necesita un par de claves para firmar las actualizaciones (`tauri signer generate`) y su clave pública en la configuración.
- **Probar en Windows.** El instalador se genera, pero abrir, detectar y detener perfiles no se ha verificado en esa plataforma.
- **Prueba manual de la definición de terminado:** login de Google en 3 perfiles a la vez sobre el build empaquetado, en macOS y Ubuntu.

## Ramas y versiones

| Rama      | Para qué                                                                    |
| --------- | --------------------------------------------------------------------------- |
| `develop` | Trabajo diario. Es la rama por defecto y a la que van los pull requests     |
| `release` | Lo publicado. Solo recibe merges desde `develop` cuando se saca una versión |

Para publicar una versión:

```bash
npm version <patch|minor|major> --no-git-tag-version   # en develop; sube también la de src-tauri/Cargo.toml; luego commit
git checkout release && git merge --ff-only develop
git tag v<versión> && git push origin release develop v<versión>
```

La versión de la app sale de `package.json` (Tauri la lee desde ahí). El tag `v*` dispara el workflow de [release](../.github/workflows/release.yml): compila en macOS (universal), Linux (x64 y arm64) y Windows (x64) y adjunta los instaladores a un GitHub Release. El workflow de [CI](../.github/workflows/ci.yml) corre lint, tipos y tests de la interfaz y de Rust en cada push a `develop` o `release` y en cada pull request.

## Software de terceros

Para **usar** la app solo necesitas un navegador basado en Chromium instalado (Chrome, Chromium, Brave o Edge). No se incluye ni se redistribuye ninguno. La ventana usa el motor web del sistema operativo (WebKit, WebKitGTK o WebView2), que tampoco se redistribuye.

La app empaquetada incluye:

| Componente                                                                  | Para qué                        | Licencia         |
| --------------------------------------------------------------------------- | ------------------------------- | ---------------- |
| [Tauri](https://tauri.app) y sus plugins dialog, opener y single-instance   | Ventana, IPC y diálogos         | MIT o Apache-2.0 |
| [serde](https://serde.rs), serde_json, chrono, uuid, url, libc, gethostname | Datos, fechas y procesos (Rust) | MIT o Apache-2.0 |
| [React](https://react.dev) y React DOM                                      | Interfaz                        | MIT              |
| [Tailwind CSS](https://tailwindcss.com)                                     | Estilos                         | MIT              |
| [Manrope](https://github.com/sharanda/manrope) (vía Fontsource)             | Tipografía de la interfaz       | OFL-1.1          |
| [IBM Plex Mono](https://github.com/IBM/plex) (vía Fontsource)               | Tipografía monoespaciada        | OFL-1.1          |

Para **desarrollar y compilar** hacen falta además Node 22 o superior, Rust y estas herramientas:

| Herramienta                                                    | Para qué                          | Licencia         |
| -------------------------------------------------------------- | --------------------------------- | ---------------- |
| [Tauri CLI](https://tauri.app)                                 | Compilación e instaladores        | MIT o Apache-2.0 |
| [TypeScript](https://www.typescriptlang.org)                   | Lenguaje de la interfaz           | Apache-2.0       |
| [Vite](https://vite.dev)                                       | Compilación y recarga en caliente | MIT              |
| [Vitest](https://vitest.dev)                                   | Tests de la interfaz              | MIT              |
| [ESLint](https://eslint.org) y [Prettier](https://prettier.io) | Lint y formato                    | MIT              |

Cada componente conserva su propia licencia; la de Silo Browser se aplica solo al código de este repositorio. Las listas completas con versiones exactas están en [package-lock.json](../package-lock.json) y [src-tauri/Cargo.lock](../src-tauri/Cargo.lock).
