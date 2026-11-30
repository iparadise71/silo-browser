//! Navegadores: detección, argumentos, lanzamiento desacoplado y estado por `SingletonLock`.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::model::BrowserCandidate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Darwin,
    Linux,
    Win32,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Darwin
        } else if cfg!(windows) {
            Self::Win32
        } else {
            Self::Linux
        }
    }

    /// Nombre que usa la interfaz (los de Node: darwin, linux, win32).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Darwin => "darwin",
            Self::Linux => "linux",
            Self::Win32 => "win32",
        }
    }
}

/* ---------- Detección ---------- */

pub struct KnownBrowser {
    pub id: &'static str,
    pub name: &'static str,
    pub paths: Vec<String>,
}

fn s(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

/// Rutas conocidas por plataforma, en orden de preferencia.
pub fn known_browsers(platform: Platform, env: &HashMap<String, String>) -> Vec<KnownBrowser> {
    let kb = |id, name, paths| KnownBrowser { id, name, paths };
    match platform {
        Platform::Darwin => {
            let app = |bundle: &str, bin: &str| {
                let mut v = vec![format!("/Applications/{bundle}.app/Contents/MacOS/{bin}")];
                if let Some(home) = env.get("HOME") {
                    v.push(s(Path::new(home)
                        .join("Applications")
                        .join(format!("{bundle}.app"))
                        .join("Contents/MacOS")
                        .join(bin)));
                }
                v
            };
            vec![
                kb("chrome", "Google Chrome", app("Google Chrome", "Google Chrome")),
                kb("brave", "Brave", app("Brave Browser", "Brave Browser")),
                kb("edge", "Microsoft Edge", app("Microsoft Edge", "Microsoft Edge")),
                kb("chromium", "Chromium", app("Chromium", "Chromium")),
            ]
        }
        Platform::Linux => {
            let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            vec![
                kb(
                    "chrome",
                    "Google Chrome",
                    v(&["/usr/bin/google-chrome-stable", "/usr/bin/google-chrome", "/opt/google/chrome/chrome"]),
                ),
                kb(
                    "brave",
                    "Brave",
                    v(&["/usr/bin/brave-browser", "/usr/bin/brave-browser-stable", "/opt/brave.com/brave/brave"]),
                ),
                kb(
                    "edge",
                    "Microsoft Edge",
                    v(&["/usr/bin/microsoft-edge-stable", "/usr/bin/microsoft-edge", "/opt/microsoft/msedge/msedge"]),
                ),
                kb(
                    "chromium",
                    "Chromium",
                    v(&["/usr/bin/chromium", "/usr/bin/chromium-browser", "/snap/bin/chromium"]),
                ),
            ]
        }
        Platform::Win32 => {
            let roots: Vec<&String> =
                ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"].iter().filter_map(|k| env.get(*k)).collect();
            let under = |rel: &[&str]| {
                roots
                    .iter()
                    .map(|r| {
                        let mut p = PathBuf::from(r.as_str());
                        for part in rel {
                            p.push(part);
                        }
                        s(p)
                    })
                    .collect::<Vec<_>>()
            };
            vec![
                kb("chrome", "Google Chrome", under(&["Google", "Chrome", "Application", "chrome.exe"])),
                kb("brave", "Brave", under(&["BraveSoftware", "Brave-Browser", "Application", "brave.exe"])),
                kb("edge", "Microsoft Edge", under(&["Microsoft", "Edge", "Application", "msedge.exe"])),
                kb("chromium", "Chromium", under(&["Chromium", "Application", "chrome.exe"])),
            ]
        }
    }
}

/// Aviso para navegadores que no pueden usar la carpeta de datos de Silo.
pub fn warning_for(path: &str) -> Option<String> {
    path.starts_with("/snap/").then(|| {
        "Instalado como snap: el confinamiento puede impedir usar la carpeta de Silo Browser. Prefiere el paquete .deb."
            .to_string()
    })
}

pub trait DetectDeps: Send + Sync {
    fn is_executable(&self, path: &str) -> bool;
    fn version(&self, path: &str) -> Option<String>;
}

pub fn detect_browsers(
    platform: Platform,
    env: &HashMap<String, String>,
    deps: &dyn DetectDeps,
) -> Vec<BrowserCandidate> {
    known_browsers(platform, env)
        .into_iter()
        .map(|b| match b.paths.iter().find(|p| deps.is_executable(p)) {
            None => BrowserCandidate {
                id: b.id.into(),
                name: b.name.into(),
                path: b.paths.first().cloned().unwrap_or_default(),
                version: None,
                found: false,
                warning: None,
            },
            Some(path) => BrowserCandidate {
                id: b.id.into(),
                name: b.name.into(),
                path: path.clone(),
                version: deps.version(path),
                found: true,
                warning: warning_for(path),
            },
        })
        .collect()
}

/// Último componente de una ruta, con `/` o `\` como separador.
pub fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Un nombre de ejecutable que parece Chromium. Evita que se elija cualquier binario.
pub fn looks_like_chromium(path: &str) -> bool {
    let name = basename(path).to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    ["chrome", "chromium", "brave", "msedge", "edge", "vivaldi", "opera", "thorium", "helium"]
        .iter()
        .any(|k| name.contains(k))
}

/// Un ejecutable elegido a mano: nombre tipo Chromium y, en Windows, solo `.exe`
/// (un `.bat` o `.cmd` lo interpretaría cmd.exe con los argumentos).
pub fn custom_browser_allowed(platform: Platform, path: &str) -> bool {
    looks_like_chromium(path) && (platform != Platform::Win32 || path.to_lowercase().ends_with(".exe"))
}

pub struct RealDetect;

impl DetectDeps for RealDetect {
    fn is_executable(&self, path: &str) -> bool {
        is_executable(path)
    }
    fn version(&self, path: &str) -> Option<String> {
        read_version(path)
    }
}

pub fn is_executable(path: &str) -> bool {
    match fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        _ => return false,
    }
    #[cfg(unix)]
    {
        let Ok(c) = std::ffi::CString::new(path) else { return false };
        // SAFETY: `c` es una cadena C válida durante la llamada.
        unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    true
}

fn first_version(text: &str) -> Option<String> {
    // Primer token tipo 131.0.6778.85.
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|t| t.contains('.') && t.split('.').all(|p| !p.is_empty()))
        .map(str::to_string)
}

/// Versión desde Info.plist en macOS (rápido) o con `--version` en Linux. En Windows no se pregunta.
pub fn read_version(path: &str) -> Option<String> {
    if cfg!(target_os = "macos") {
        if let Some(i) = path.find(".app/Contents/MacOS/") {
            let plist = Path::new(&path[..i + 4]).join("Contents/Info.plist");
            if let Ok(text) = fs::read_to_string(plist) {
                let k = "<key>CFBundleShortVersionString</key>";
                if let Some(rest) = text.find(k).map(|p| &text[p + k.len()..]) {
                    let rest = rest.trim_start();
                    if let Some(v) = rest.strip_prefix("<string>").and_then(|r| r.split('<').next()) {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    if cfg!(windows) {
        return None;
    }
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = String::new();
        let _ = io::Read::read_to_string(&mut stdout, &mut out);
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(4));
    if out.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    first_version(&out.ok()?)
}

/* ---------- Lanzar ---------- */

/// Argumentos de Chrome. Sin remote debugging ni --enable-automation: el login de Google es manual.
pub fn build_args(user_data_dir: &Path, urls: &[String], new_window: bool) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", user_data_dir.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
    ];
    if new_window {
        args.push("--new-window".into());
    }
    // Chrome abre una pestaña por cada URL, en este orden.
    args.extend(urls.iter().cloned());
    args
}

/// Lanza el navegador desacoplado de Silo: cerrar Silo no cierra Chrome.
/// Devuelve el PID; falla si el ejecutable no se pudo lanzar.
pub fn launch(bin: &str, args: &[String]) -> io::Result<Option<u32>> {
    let mut cmd = Command::new(bin);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Grupo de procesos propio: una señal a Silo no llega a Chrome.
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    // Recoge el proceso cuando termine para no dejar zombis.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(Some(pid))
}

/// Siembra el nombre del perfil en Preferences antes del primer arranque,
/// para que Chrome lo muestre en la ventana. No toca un perfil ya creado.
pub fn seed_preferences(user_data_dir: &Path, profile_name: &str) -> io::Result<()> {
    let dir = user_data_dir.join("Default");
    let file = dir.join("Preferences");
    if file.exists() {
        return Ok(());
    }
    fs::create_dir_all(&dir)?;
    let prefs =
        serde_json::json!({ "profile": { "name": profile_name }, "browser": { "has_seen_welcome_page": true } });
    fs::write(file, prefs.to_string())
}

/* ---------- ¿Está abierto? ---------- */

/// El SingletonLock de Chrome en macOS y Linux es un symlink a `<hostname>-<pid>`.
pub fn parse_singleton_target(target: &str) -> Option<(String, u32)> {
    let (host, pid) = target.rsplit_once('-')?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((host.to_string(), pid.parse().ok()?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

pub trait RunningDeps: Send + Sync {
    fn platform(&self) -> Platform;
    fn hostname(&self) -> String;
    fn readlink(&self, path: &Path) -> io::Result<String>;
    fn exists(&self, path: &Path) -> bool;
    /// El proceso existe **y** es un navegador tipo Chromium. Un PID que sigue vivo no basta:
    /// tras un cierre brusco el lock queda en disco y su PID puede ser de otro programa.
    fn is_browser(&self, pid: u32) -> bool;
    fn signal(&self, pid: u32, sig: Signal) -> io::Result<()>;
}

pub struct RealRunning;

impl RunningDeps for RealRunning {
    fn platform(&self) -> Platform {
        Platform::current()
    }
    fn hostname(&self) -> String {
        gethostname::gethostname().to_string_lossy().into_owned()
    }
    fn readlink(&self, path: &Path) -> io::Result<String> {
        Ok(fs::read_link(path)?.to_string_lossy().into_owned())
    }
    fn exists(&self, path: &Path) -> bool {
        crate::store::exists(path)
    }
    fn is_browser(&self, pid: u32) -> bool {
        process_path(pid).is_some_and(|p| looks_like_chromium(&p))
    }
    fn signal(&self, pid: u32, sig: Signal) -> io::Result<()> {
        send_signal(pid, sig)
    }
}

/// Ruta del ejecutable de un proceso vivo. `None` si no existe o no se puede consultar.
#[cfg(target_os = "macos")]
pub fn process_path(pid: u32) -> Option<String> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` tiene el tamaño que se declara; proc_pidpath escribe como mucho ese largo.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

/// En Linux, `/proc/<pid>/exe`. Si Chrome se actualizó mientras corría termina en « (deleted)».
#[cfg(all(unix, not(target_os = "macos")))]
pub fn process_path(pid: u32) -> Option<String> {
    let p = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(p.to_string_lossy().trim_end_matches(" (deleted)").to_string())
}

#[cfg(windows)]
pub fn process_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: el handle se cierra antes de salir y el búfer tiene el tamaño declarado.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE as u32;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        (alive && ok).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(unix)]
pub fn send_signal(pid: u32, sig: Signal) -> io::Result<()> {
    let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    let s = match sig {
        Signal::Term => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: envía una señal a un PID leído del SingletonLock o devuelto por el lanzamiento.
    if unsafe { libc::kill(pid, s) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// En Windows: sin /F, taskkill pide a Chrome que cierre sus ventanas (guarda la sesión); con /F lo fuerza.
#[cfg(windows)]
pub fn send_signal(pid: u32, sig: Signal) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("taskkill");
    if sig == Signal::Kill {
        cmd.arg("/F");
    }
    cmd.args(["/T", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let status = cmd.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("taskkill terminó con {status}")))
    }
}

/// Decide si hay un Chrome vivo usando esta carpeta. No depende del PID que lanzó Silo:
/// ese proceso termina enseguida si Chrome ya estaba abierto, y se pierde al reiniciar Silo.
pub fn is_profile_running(user_data_dir: &Path, deps: &dyn RunningDeps) -> bool {
    if deps.platform() == Platform::Win32 {
        // En Windows Chrome mantiene `lockfile` abierto mientras corre.
        return deps.exists(&user_data_dir.join("lockfile"));
    }
    let Ok(target) = deps.readlink(&user_data_dir.join("SingletonLock")) else { return false };
    let Some((host, pid)) = parse_singleton_target(&target) else { return false };
    // Un lock de otra máquina (carpeta compartida) no se puede verificar: se considera abierto.
    if host != deps.hostname() {
        return true;
    }
    deps.is_browser(pid)
}

/// PID del proceso principal de Chrome que tiene tomada la carpeta, leído del SingletonLock
/// (macOS y Linux). `None` si no hay lock, es de otra máquina o el proceso ya no existe.
pub fn lock_pid(user_data_dir: &Path, deps: &dyn RunningDeps) -> Option<u32> {
    if deps.platform() == Platform::Win32 {
        return None;
    }
    let target = deps.readlink(&user_data_dir.join("SingletonLock")).ok()?;
    let (host, pid) = parse_singleton_target(&target)?;
    (host == deps.hostname() && deps.is_browser(pid)).then_some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeDetect(Vec<&'static str>);
    impl DetectDeps for FakeDetect {
        fn is_executable(&self, p: &str) -> bool {
            self.0.contains(&p)
        }
        fn version(&self, p: &str) -> Option<String> {
            p.contains("chrome").then(|| "131.0.1".into())
        }
    }

    #[test]
    fn conoce_rutas_por_sistema() {
        let env = HashMap::from([("HOME".to_string(), "/Users/a".to_string())]);
        assert_eq!(
            known_browsers(Platform::Darwin, &env)[0].paths[0],
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        );
        assert!(known_browsers(Platform::Linux, &HashMap::new())[0]
            .paths
            .contains(&"/usr/bin/google-chrome-stable".to_string()));
        let env = HashMap::from([("PROGRAMFILES".to_string(), "C:\\PF".to_string())]);
        assert!(known_browsers(Platform::Win32, &env)[0].paths[0].ends_with("chrome.exe"));
    }

    #[test]
    fn marca_encontrados_version_y_aviso_de_snap() {
        let list = detect_browsers(
            Platform::Linux,
            &HashMap::new(),
            &FakeDetect(vec!["/usr/bin/google-chrome-stable", "/snap/bin/chromium"]),
        );
        let by = |id: &str| list.iter().find(|b| b.id == id).unwrap().clone();
        let chrome = by("chrome");
        assert!(chrome.found);
        assert_eq!(chrome.version.as_deref(), Some("131.0.1"));
        assert_eq!(chrome.path, "/usr/bin/google-chrome-stable");
        assert!(!by("brave").found);
        assert!(by("chromium").warning.unwrap().contains("snap"));
        assert!(warning_for("/usr/bin/chromium").is_none());
    }

    #[test]
    fn reconoce_ejecutables_tipo_chromium() {
        assert!(looks_like_chromium("/opt/google/chrome/chrome"));
        assert!(looks_like_chromium("C:\\x\\msedge.exe"));
        assert!(!looks_like_chromium("/bin/rm"));
    }

    #[test]
    fn en_windows_solo_exe() {
        assert!(custom_browser_allowed(Platform::Win32, "C:\\x\\chrome.exe"));
        assert!(!custom_browser_allowed(Platform::Win32, "C:\\x\\chrome.bat"));
        assert!(!custom_browser_allowed(Platform::Win32, "C:\\x\\chrome.cmd"));
        assert!(custom_browser_allowed(Platform::Linux, "/opt/thorium/thorium-browser"));
        assert!(!custom_browser_allowed(Platform::Linux, "/bin/ls"));
    }

    #[test]
    fn version_de_la_salida() {
        assert_eq!(first_version("Google Chrome 131.0.6778.85 \n").as_deref(), Some("131.0.6778.85"));
        assert_eq!(first_version("sin version"), None);
    }

    #[test]
    fn arma_argumentos_sin_automatizacion() {
        let d = Path::new("/d");
        assert_eq!(
            build_args(d, &["https://mail.google.com".into()], false),
            vec!["--user-data-dir=/d", "--no-first-run", "--no-default-browser-check", "https://mail.google.com"]
        );
        let two = build_args(d, &["https://b.test".into(), "https://a.test".into()], false);
        assert_eq!(&two[3..], &["https://b.test", "https://a.test"]);
        assert_eq!(build_args(d, &[], false).len(), 3);
        let args = build_args(d, &[], true);
        assert!(args.contains(&"--new-window".to_string()));
        assert!(!args.join(" ").contains("remote-debugging") && !args.join(" ").contains("enable-automation"));
    }

    #[cfg(unix)]
    #[test]
    fn lanza_un_ejecutable_real() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args.txt");
        let bin = dir.path().join("fake-chrome");
        let o = out.display();
        // Escribe a un temporal y renombra: el test nunca lee un archivo a medio escribir.
        fs::write(&bin, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{o}.tmp\" && mv \"{o}.tmp\" \"{o}\"\n")).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let args = build_args(Path::new("/tmp/p 1"), &["https://x.test".into()], false);
        let pid = launch(bin.to_str().unwrap(), &args).unwrap();
        assert!(pid.unwrap() > 0);
        let mut text = String::new();
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            text = fs::read_to_string(&out).unwrap_or_default();
            if !text.is_empty() {
                break;
            }
        }
        assert_eq!(
            text.trim().lines().collect::<Vec<_>>(),
            vec!["--user-data-dir=/tmp/p 1", "--no-first-run", "--no-default-browser-check", "https://x.test"]
        );
    }

    #[test]
    fn falla_si_el_ejecutable_no_existe() {
        let e = launch("/no/existe/chrome", &[]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn siembra_preferences_una_vez() {
        let dir = tempfile::tempdir().unwrap();
        seed_preferences(dir.path(), "Trabajo").unwrap();
        let file = dir.path().join("Default").join("Preferences");
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["profile"]["name"], "Trabajo");
        fs::write(&file, r#"{"profile":{"name":"Chrome lo cambió"}}"#).unwrap();
        seed_preferences(dir.path(), "Otro").unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("Chrome lo cambió"));
    }

    struct Fake {
        platform: Platform,
        link: Option<&'static str>,
        browser: bool,
        exists: bool,
    }
    impl RunningDeps for Fake {
        fn platform(&self) -> Platform {
            self.platform
        }
        fn hostname(&self) -> String {
            "mi-mac".into()
        }
        fn readlink(&self, _: &Path) -> io::Result<String> {
            self.link.map(String::from).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn exists(&self, _: &Path) -> bool {
            self.exists
        }
        fn is_browser(&self, _: u32) -> bool {
            self.browser
        }
        fn signal(&self, _: u32, _: Signal) -> io::Result<()> {
            Ok(())
        }
    }
    const LINUX: Fake = Fake { platform: Platform::Linux, link: Some("mi-mac-4242"), browser: true, exists: false };

    #[test]
    fn parsea_host_y_pid() {
        assert_eq!(parse_singleton_target("mi-mac.local-123"), Some(("mi-mac.local".into(), 123)));
        assert_eq!(parse_singleton_target("basura"), None);
    }

    #[test]
    fn abierto_segun_el_lock() {
        let p = Path::new("/p");
        assert!(is_profile_running(p, &LINUX));
        // Lock que quedó tras un cierre brusco, con un PID que hoy es de otro programa.
        assert!(!is_profile_running(p, &Fake { browser: false, ..LINUX }));
        assert_eq!(lock_pid(p, &Fake { browser: false, ..LINUX }), None);
        assert!(!is_profile_running(p, &Fake { link: None, ..LINUX }));
        // Lock de otra máquina: se considera abierto.
        assert!(is_profile_running(p, &Fake { link: Some("otra-1"), browser: false, ..LINUX }));
        // Windows usa lockfile.
        assert!(is_profile_running(p, &Fake { platform: Platform::Win32, exists: true, ..LINUX }));
    }

    #[cfg(unix)]
    #[test]
    fn un_lock_real_con_un_pid_que_no_es_navegador_no_cuenta() {
        // El PID es el de este test: está vivo, pero no es Chrome. Antes se daba por abierto
        // y al salir de Silo se le mandaba SIGKILL.
        let dir = tempfile::tempdir().unwrap();
        let host = RealRunning.hostname();
        std::os::unix::fs::symlink(format!("{host}-{}", std::process::id()), dir.path().join("SingletonLock")).unwrap();
        assert!(process_path(std::process::id()).is_some());
        assert!(!is_profile_running(dir.path(), &RealRunning));
        assert_eq!(lock_pid(dir.path(), &RealRunning), None);
    }

    /// Integración con el Chrome instalado (opt-in): SILO_REAL_CHROME=1 cargo test -- --ignored
    #[cfg(unix)]
    #[test]
    #[ignore]
    fn chrome_real_abre_y_cierra() {
        let env: HashMap<String, String> = std::env::vars().collect();
        let found = detect_browsers(Platform::current(), &env, &RealDetect)
            .into_iter()
            .find(|b| b.found)
            .expect("no hay Chrome/Chromium instalado");
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("perfil");
        let mut args = build_args(&profile, &[], false);
        args.extend(["--headless=new".into(), "about:blank".into()]);
        let pid = launch(&found.path, &args).unwrap();
        let wait = |want: bool| {
            (0..40).any(|_| {
                std::thread::sleep(Duration::from_millis(250));
                is_profile_running(&profile, &RealRunning) == want
            })
        };
        assert!(wait(true), "Chrome no tomó la carpeta");
        // El PID del SingletonLock es el que Silo Browser usa para cerrar el perfil al salir.
        assert_eq!(lock_pid(&profile, &RealRunning), pid);
        send_signal(lock_pid(&profile, &RealRunning).unwrap(), Signal::Term).unwrap();
        assert!(wait(false), "Chrome no se cerró con SIGTERM");
    }
}
