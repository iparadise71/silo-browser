<p align="center">
  <img src="build/icon.png" alt="" width="112" height="112">
</p>

<h1 align="center">Silo Browser</h1>

<p align="center">
  <strong>Todas tus cuentas de Google, sin mezclarse nunca.</strong><br>
  Cada cuenta en su propio Chrome, aislado y listo con un clic.
</p>

<p align="center">
  <a href="https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-universal.dmg"><strong>Descargar para macOS</strong></a> ·
  <a href="https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-x64-setup.exe"><strong>Windows</strong></a> ·
  <a href="https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-amd64.deb"><strong>Ubuntu / Debian</strong></a> ·
  <a href="https://github.com/iparadise71/silo-browser/releases/latest">Todas las versiones</a>
</p>

<p align="center">
  <img src="docs/captura.png" alt="Biblioteca de perfiles de Silo Browser: tarjetas por perfil con su grupo, pestañas de inicio, estado abierto o cerrado y botón Abrir" width="860">
</p>

<p align="center"><em>Isolated Chrome profiles, each with its own account, session and startup tabs. One click to open.</em></p>

## Basta de cerrar sesión

Trabajo, personal, cada cliente: si manejas varias cuentas de Google ya conoces el problema. Gmail abre la cuenta equivocada, Drive no encuentra el archivo y Ads te pide volver a entrar.

**Silo Browser le da a cada cuenta su propio Chrome.** Cookies, historial, extensiones y sesión viven en un perfil separado. Lo que pasa en un perfil se queda en ese perfil.

- 🔒 **Aislamiento real.** Cada perfil tiene su propia carpeta de datos, no una pestaña "privada".
- ⚡ **Un clic.** Cada perfil abre con sus pestañas de siempre: Gmail, Drive, Ads, lo que uses.
- 🧭 **Tu Chrome de siempre.** No es un navegador nuevo: usa el Chrome, Chromium, Brave o Edge que ya tienes. Entras a Google como siempre, sin automatización ni trucos.
- 🪶 **Pesa poco.** Un instalador de 2 a 6 MB y 62 MB de RAM en reposo.

## Lo que puedes hacer

|                         |                                                                            |
| ----------------------- | -------------------------------------------------------------------------- |
| **Pestañas de inicio**  | Hasta 10 por perfil, en el orden que elijas                                |
| **Grupos**              | Ordena los perfiles (Clientes, Agencia…) y abre un grupo entero de una vez |
| **Estado en vivo**      | Ves qué está abierto, abres otra ventana o lo detienes cuando terminas     |
| **Búsqueda rápida**     | Por nombre, grupo, notas o sitio, con `⌘K` / `Ctrl+K`                      |
| **Acciones en lote**    | Selecciona varios perfiles y ábrelos, detenlos o muévelos juntos           |
| **Duplicar sin sesión** | Copia la configuración de un perfil sin llevarte sus cookies               |
| **Actividad**           | Un registro de lo que se abrió y se cerró                                  |
| **Salida ordenada**     | Al salir, cada Chrome guarda su sesión antes de cerrarse                   |
| **Tema claro y oscuro** | Y atajos de teclado para casi todo                                         |

## Descargar

Solo necesitas tener instalado Chrome, Chromium, Brave o Edge.

| Sistema                              | Descarga                                                                                                                            | Cómo instalar                                   |
| ------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------- |
| macOS 10.15+ (Apple Silicon e Intel) | [Silo-Browser-universal.dmg](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-universal.dmg)       | Abre el `.dmg` y arrastra la app a Aplicaciones |
| Windows 10/11 (x64)                  | [Silo-Browser-x64-setup.exe](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-x64-setup.exe)       | Ejecuta el instalador                           |
| Ubuntu 22.04+ / Debian 12+ (x64)     | [Silo-Browser-amd64.deb](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-amd64.deb)               | `sudo apt install ./Silo-Browser-amd64.deb`     |
| Ubuntu 22.04+ / Debian 12+ (ARM)     | [Silo-Browser-arm64.deb](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-arm64.deb)               | `sudo apt install ./Silo-Browser-arm64.deb`     |
| Linux, cualquier distro (x64)        | [Silo-Browser-amd64.AppImage](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-amd64.AppImage)     | `chmod +x` y ejecutar                           |
| Linux, cualquier distro (ARM)        | [Silo-Browser-aarch64.AppImage](https://github.com/iparadise71/silo-browser/releases/latest/download/Silo-Browser-aarch64.AppImage) | `chmod +x` y ejecutar                           |

Estos enlaces siempre descargan la última versión. Para actualizar, instala la nueva encima: tus perfiles se conservan.

<details>
<summary><strong>Primera apertura en macOS y Windows</strong></summary>

La app todavía no está firmada con certificados de Apple ni de Microsoft, así que la primera vez el sistema muestra un aviso.

- **macOS:** ábrela una vez, ve a Ajustes del Sistema › Privacidad y seguridad y pulsa «Abrir igualmente». Si dice que está dañada, ejecuta `xattr -dr com.apple.quarantine "/Applications/Silo Browser.app"`.
- **Windows:** en el aviso de SmartScreen pulsa «Más información › Ejecutar de todas formas». La app usa WebView2, que ya viene en Windows 10 y 11 actualizados.

</details>

<details>
<summary><strong>Verificar la descarga</strong></summary>

Cada versión publica un archivo [`SHA256SUMS`](https://github.com/iparadise71/silo-browser/releases/latest/download/SHA256SUMS) con la huella de cada instalador:

```bash
shasum -a 256 Silo-Browser-universal.dmg               # macOS
sha256sum Silo-Browser-amd64.deb                       # Linux
certutil -hashfile Silo-Browser-x64-setup.exe SHA256   # Windows
```

En Linux es mejor el `.deb`: la AppImage trae su propio motor web y no recibe las actualizaciones de seguridad del sistema.

</details>

## Privada por diseño

- Todo queda en tu equipo. No hay cuentas, servidores ni telemetría.
- La carpeta de cada perfil solo la puede leer tu usuario.
- Silo Browser no controla Chrome a distancia: lo abre y lo cierra como lo harías tú.

## Un proyecto personal

Silo Browser es un proyecto de pasatiempo, hecho en el tiempo libre para resolver una necesidad propia. Es gratis para uso no comercial ([PolyForm Noncommercial 1.0.0](LICENSE.md)), se entrega tal cual y sin soporte garantizado. ¿Encontraste un error o tienes una idea? Abre un [issue](https://github.com/iparadise71/silo-browser/issues).

Se construyó con asistencia de IA: Claude (Anthropic) escribió el código, los tests y la documentación, con las decisiones, las pruebas y la revisión a cargo de una persona.

¿Quieres compilarlo o contribuir? La guía está en [docs/desarrollo.md](docs/desarrollo.md).

<sub>Silo Browser no está afiliado a Google. Chrome y Google son marcas de Google LLC.</sub>
