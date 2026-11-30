//! Arranque de Tauri: ventana, menú, puente con la interfaz y salida ordenada.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::browser::{self, Platform, RealDetect, RealRunning};
use crate::ipc::{self, Host};
use crate::model::{ActivityKind, Result, SiloError};
use crate::repository::ProfileRepository;
use crate::service::{ServiceDeps, ServiceEvent, SiloService, StopOptions};
use crate::store::FileStore;

const MAIN: &str = "main";

struct AppState {
    service: Arc<SiloService>,
    data_dir: PathBuf,
    profiles_dir: PathBuf,
    /// true cuando ya se cerraron los perfiles y la app puede terminar.
    quitting: AtomicBool,
    quit_pending: AtomicBool,
    zoom: Mutex<f64>,
}

/// Datos en `<config>/silo-browser`, la misma carpeta que usaba la versión Electron:
/// `~/Library/Application Support` (macOS), `~/.config` (Linux) y `%APPDATA%` (Windows).
/// `SILO_USER_DATA` permite pruebas aisladas sin tocar los datos reales.
fn data_dir(app: &AppHandle) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(d) = std::env::var_os("SILO_USER_DATA").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    Ok(app.path().config_dir()?.join("silo-browser"))
}

struct TauriHost(AppHandle);

impl Host for TauriHost {
    fn reveal(&self, path: &std::path::Path) -> Result<()> {
        self.0
            .opener()
            .open_path(path.to_string_lossy(), None::<&str>)
            .map_err(|e| SiloError::internal(format!("No se pudo abrir la carpeta: {e}")))
    }

    fn open_url(&self, url: &str) -> Result<()> {
        self.0
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|e| SiloError::internal(format!("No se pudo abrir el enlace: {e}")))
    }

    fn pick_browser(&self) -> Option<String> {
        let mut d = self.0.dialog().file().set_title("Elige el navegador");
        match Platform::current() {
            Platform::Darwin => d = d.set_directory("/Applications"),
            Platform::Linux => d = d.set_directory("/usr/bin"),
            Platform::Win32 => d = d.add_filter("Programas", &["exe"]),
        }
        if let Some(w) = self.0.get_webview_window(MAIN) {
            d = d.set_parent(&w);
        }
        let picked = d.blocking_pick_file()?;
        picked.into_path().ok().map(|p| p.to_string_lossy().into_owned())
    }

    fn info(&self) -> Value {
        let st = self.0.state::<AppState>();
        json!({
            "version": self.0.package_info().version.to_string(),
            "platform": Platform::current().as_str(),
            "dataDir": st.data_dir,
            "profilesDir": st.profiles_dir,
        })
    }

    fn profiles_dir(&self) -> PathBuf {
        self.0.state::<AppState>().profiles_dir.clone()
    }

    fn quit(&self) {
        request_quit(self.0.clone());
    }

    fn zoom(&self, how: &str) {
        set_zoom(&self.0, how);
    }
}

fn set_zoom(app: &AppHandle, how: &str) {
    let st = app.state::<AppState>();
    let mut z = st.zoom.lock().unwrap_or_else(|e| e.into_inner());
    *z = match how {
        "in" => (*z + 0.1).min(2.0),
        "out" => (*z - 0.1).max(0.5),
        _ => 1.0,
    };
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.set_zoom(*z);
    }
}

/// Único comando: la interfaz llama `silo_invoke(channel, args)` y recibe el sobre `{ ok, ... }`.
/// Corre en un hilo aparte porque algunos canales esperan (detener perfiles, diálogos).
#[tauri::command]
async fn silo_invoke(app: AppHandle, channel: String, args: Value) -> Value {
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<AppState>().service.clone();
        ipc::envelope(ipc::dispatch(&service, &TauriHost(app), &channel, args))
    })
    .await;
    joined.unwrap_or_else(|e| ipc::envelope(Err(SiloError::internal(format!("Error inesperado: {e}")))))
}

/// Pide confirmación si hay perfiles abiertos, los cierra (Chrome guarda la sesión) y sale.
fn request_quit(app: AppHandle) {
    let st = app.state::<AppState>();
    if st.quitting.load(Ordering::SeqCst) || st.quit_pending.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let service = st.service.clone();
        service.poll();
        let n = service.snapshot().running.len();
        if n > 0 && std::env::var_os("SILO_SKIP_QUIT_CONFIRM").is_none() {
            let msg = if n == 1 {
                "¿Cerrar Silo Browser y el perfil abierto?".to_string()
            } else {
                format!("¿Cerrar Silo Browser y los {n} perfiles abiertos?")
            };
            let mut d = app
                .dialog()
                .message(format!("{msg}\n\nChrome guarda la sesión de cada perfil antes de cerrarse."))
                .title("Silo Browser")
                .kind(MessageDialogKind::Info)
                .buttons(MessageDialogButtons::OkCancelCustom("Cerrar todo".into(), "Cancelar".into()));
            if let Some(w) = app.get_webview_window(MAIN) {
                d = d.parent(&w);
            }
            if !d.blocking_show() {
                st.quit_pending.store(false, Ordering::SeqCst);
                return;
            }
        }
        service.stop_polling();
        if n > 0 {
            let r = service.close_all(StopOptions::default());
            if !r.failed.is_empty() {
                eprintln!("[quit] no se pudieron cerrar: {}", r.failed.join(", "));
            }
        }
        st.quitting.store(true, Ordering::SeqCst);
        app.exit(0);
    });
}

/// La ventana solo muestra la interfaz empaquetada: no navega a sitios externos.
fn allowed_navigation(url: &tauri::Url) -> bool {
    url.scheme() == "tauri"
        || url.host_str() == Some("tauri.localhost")
        || (cfg!(debug_assertions) && url.host_str() == Some("localhost"))
}

fn create_window(app: &AppHandle) -> tauri::Result<()> {
    let builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::default())
        .title("Silo Browser")
        .inner_size(1240.0, 800.0)
        .min_inner_size(880.0, 580.0)
        .background_color(tauri::window::Color(11, 17, 32, 255))
        .on_navigation(allowed_navigation);
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(18.0, 21.0));
    let win = builder.build()?;
    // Cerrar la ventana cierra la app (también en macOS) y, con ella, los perfiles abiertos.
    let handle = app.clone();
    win.on_window_event(move |e| {
        if let WindowEvent::CloseRequested { api, .. } = e {
            if !handle.state::<AppState>().quitting.load(Ordering::SeqCst) {
                api.prevent_close();
                request_quit(handle.clone());
            }
        }
    });
    Ok(())
}

#[cfg(target_os = "macos")]
fn build_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem as P, Submenu};
    let sep = || P::separator(app);
    let item = |id: &str, label: &str, accel: &str| MenuItem::with_id(app, id, label, true, Some(accel));
    let about = AboutMetadata { name: Some("Silo Browser".into()), ..Default::default() };
    let app_menu = Submenu::with_items(
        app,
        "Silo Browser",
        true,
        &[
            &P::about(app, Some("Acerca de Silo Browser"), Some(about))?,
            &sep()?,
            &item("settings", "Ajustes…", "Cmd+,")?,
            &sep()?,
            &P::hide(app, Some("Ocultar Silo Browser"))?,
            &P::hide_others(app, Some("Ocultar otros"))?,
            &P::show_all(app, Some("Mostrar todo"))?,
            &sep()?,
            &item("quit", "Salir de Silo Browser", "Cmd+Q")?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "Archivo",
        true,
        &[&item("new-profile", "Nuevo perfil", "CmdOrCtrl+N")?, &P::close_window(app, Some("Cerrar ventana"))?],
    )?;
    let edit = Submenu::with_items(
        app,
        "Edición",
        true,
        &[
            &P::undo(app, Some("Deshacer"))?,
            &P::redo(app, Some("Rehacer"))?,
            &sep()?,
            &P::cut(app, Some("Cortar"))?,
            &P::copy(app, Some("Copiar"))?,
            &P::paste(app, Some("Pegar"))?,
            &P::select_all(app, Some("Seleccionar todo"))?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "Ver",
        true,
        &[
            &item("zoom-reset", "Tamaño real", "CmdOrCtrl+0")?,
            &item("zoom-in", "Acercar", "CmdOrCtrl+=")?,
            &item("zoom-out", "Alejar", "CmdOrCtrl+-")?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Ventana",
        true,
        &[&P::minimize(app, Some("Minimizar"))?, &P::maximize(app, Some("Zoom"))?],
    )?;
    Menu::with_items(app, &[&app_menu, &file, &edit, &view, &window])
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "settings" => {
            let _ = app.emit("menu:settings", ());
        }
        "new-profile" => {
            let _ = app.emit("menu:new-profile", ());
        }
        "quit" => request_quit(app.clone()),
        "zoom-in" => set_zoom(app, "in"),
        "zoom-out" => set_zoom(app, "out"),
        "zoom-reset" => set_zoom(app, "reset"),
        _ => {}
    }
}

fn setup(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let data_dir = data_dir(&handle)?;
    let profiles_dir = data_dir.join("profiles");
    // Solo para el usuario, también las carpetas que ya existían de antes.
    crate::store::private_dir(&data_dir)?;
    crate::store::private_dir(&profiles_dir)?;
    for entry in fs::read_dir(&profiles_dir)?.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = crate::store::private_dir(&entry.path());
        }
    }
    let (repo, recovered) = ProfileRepository::open(FileStore::new(data_dir.join("silo.json")))?;

    let emitter = handle.clone();
    let service = SiloService::new(ServiceDeps {
        repo,
        profiles_dir: profiles_dir.clone(),
        platform: Platform::current(),
        env: std::env::vars().collect(),
        detect: Box::new(RealDetect),
        running: Box::new(RealRunning),
        launch: Box::new(browser::launch),
        now: Box::new(chrono::Utc::now),
        emit: Box::new(move |e| {
            let _ = match e {
                ServiceEvent::State(s) => emitter.emit("state:changed", s),
                ServiceEvent::Activity(a) => emitter.emit("activity:added", a),
            };
        }),
        recheck_after_open: Some(Duration::from_millis(2500)),
    });
    if let Some(backup) = recovered {
        service.log_system(
            ActivityKind::Error,
            &format!("El archivo de datos estaba dañado. Se guardó una copia en {}.", backup.display()),
        );
    }
    service.start_polling(Duration::from_secs(2));
    app.manage(AppState {
        service,
        data_dir,
        profiles_dir,
        quitting: AtomicBool::new(false),
        quit_pending: AtomicBool::new(false),
        zoom: Mutex::new(1.0),
    });

    #[cfg(target_os = "macos")]
    app.set_menu(build_menu(&handle)?)?;
    app.on_menu_event(|app, e| on_menu(app, e.id().as_ref()));

    create_window(&handle)?;
    Ok(())
}

pub fn run() {
    // WebKitGTK con DMA-BUF deja la ventana en blanco en algunas GPU (NVIDIA, VMs).
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    let app = tauri::Builder::default()
        // Una sola instancia: abrir la app otra vez enfoca la ventana existente.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window(MAIN) {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![silo_invoke])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("no se pudo iniciar Silo Browser");

    app.run(|handle, event| match event {
        // ⌘Q, Salir o el sistema pidiendo cerrar: primero se cierran los perfiles.
        RunEvent::ExitRequested { api, .. } if !handle.state::<AppState>().quitting.load(Ordering::SeqCst) => {
            api.prevent_exit();
            request_quit(handle.clone());
        }
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => {
            if let Some(w) = handle.get_webview_window(MAIN) {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
        _ => {}
    });
}
