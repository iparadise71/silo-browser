# Stack y funcionamiento

Resumen operativo de Silo Browser. El detalle de historias está en el [epic](epic.md). Los ajustes de diseño están en el [análisis](analisis.md).

## Stack

| Capa | Tecnología |
|---|---|
| App | Tauri 2: backend en Rust, interfaz en el WebView del sistema |
| Interfaz | React + Tailwind, compilada con Vite |
| Datos de la app | JSON en el disco, validado en Rust |
| Empaquetado | Tauri bundler: `.dmg` (universal), `.deb`, AppImage y `.exe` (NSIS) |
| Calidad | ESLint, Prettier y Vitest para la interfaz; `cargo test` y clippy para el backend |

El backend en Rust guarda los perfiles, lanza Chrome y vigila qué perfiles están abiertos. La interfaz llama a un único comando (`silo_invoke`) con un canal (`profiles:open`, `profiles:create`…) y escucha eventos (`state:changed`, `activity:added`). El contrato está en `src/shared/ipc.ts` y se valida en `src-tauri/src/ipc.rs`.

### Por qué Tauri y no Electron

Electron empaqueta un Chromium entero con cada app. Silo no lo necesita, porque abre el Chrome que ya tienes instalado. Con Tauri la ventana usa el motor web del sistema: WebKit en macOS, WebKitGTK en Linux y WebView2 en Windows.

Medido en macOS con los mismos datos de ejemplo (versión 0.1.0 con Electron frente a 0.2.0 con Tauri):

| | Electron | Tauri |
|---|---|---|
| Instalador macOS | 122 MB (solo arm64) | 5,4 MB (universal) |
| App instalada | 265 MB | 10,7 MB |
| Memoria física en reposo | 125 MB | 62 MB |

El costo es que la interfaz corre en tres motores distintos y hay que probarla en los tres. Además, si la Fase 2 (pestañas embebidas) llega a hacerse, en macOS usaría WebKit en lugar de Chromium. Eso queda para el spike H9.

## Cómo funciona

1. Creas un perfil con nombre, color e ícono.
2. La app le asigna un id y crea la carpeta `<datos>/profiles/<id>/`.
3. La lista muestra esas tarjetas. El buscador filtra en local.
4. Al cerrar Silo Browser, la lista y las carpetas siguen en el disco y los perfiles abiertos se cierran (con confirmación).

`<datos>` es la misma carpeta que usaba la versión Electron: `~/Library/Application Support/silo-browser/` en macOS, `~/.config/silo-browser/` en Linux y `%APPDATA%\silo-browser\` en Windows. Al actualizar no se pierde nada.

## Cómo abre Chrome aislado

«Abrir» ejecuta el Chrome instalado en la máquina, en un proceso aparte:

```text
Google Chrome --user-data-dir="<datos>/profiles/<id>" --no-first-run --no-default-browser-check
```

Esa carpeta es el perfil completo: cookies, sesión de Google, historial y extensiones. Otro perfil apunta a otra carpeta, así que no comparten nada.

El proceso arranca en su propio grupo de procesos (desacoplado de Silo). Al salir de Silo Browser, la app cierra esos Chrome: les envía SIGTERM (Chrome guarda la sesión) usando el PID del `SingletonLock` y fuerza con SIGKILL los que no terminen en 6 s. En Windows usa `taskkill` sobre el PID del lanzamiento, primero sin `/F` y después con `/F`.

En Mac se lanza el binario `Google Chrome.app/Contents/MacOS/Google Chrome`. El comando `open -a` reutiliza el perfil por defecto del sistema y no sirve para aislar.

Si ese perfil ya está abierto, Chrome reutiliza el mismo proceso. Silo lo detecta con el `SingletonLock` de la carpeta y no lanza una segunda copia.

Flags que no se usan: remote debugging y `--enable-automation`. El login de Google es manual, dentro de Chrome real.
