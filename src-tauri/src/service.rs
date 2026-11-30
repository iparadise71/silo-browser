//! Reglas de Silo: abrir, detener, eliminar, sondeo abierto/cerrado y registro de actividad.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::browser::{
    basename, build_args, custom_browser_allowed, detect_browsers, is_profile_running, lock_pid, seed_preferences,
    DetectDeps, Platform, RunningDeps, Signal,
};
use crate::model::{
    iso, ActivityEntry, ActivityKind, BrowserCandidate, BrowserState, ErrorCode, Group, Profile, ProfileInput,
    ProfilePatch, Result, SiloError, Snapshot, StopResult,
};
use crate::repository::ProfileRepository;

pub type LaunchFn = Box<dyn Fn(&str, &[String]) -> std::io::Result<Option<u32>> + Send + Sync>;
pub type Emit = Box<dyn Fn(ServiceEvent) + Send + Sync>;

#[derive(Clone, Debug)]
pub enum ServiceEvent {
    State(Snapshot),
    Activity(ActivityEntry),
}

pub struct ServiceDeps {
    pub repo: ProfileRepository,
    pub profiles_dir: PathBuf,
    pub platform: Platform,
    pub env: HashMap<String, String>,
    pub detect: Box<dyn DetectDeps>,
    pub running: Box<dyn RunningDeps>,
    pub launch: LaunchFn,
    pub now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    pub emit: Emit,
    /// Espera antes de volver a sondear tras abrir. `None` en tests.
    pub recheck_after_open: Option<Duration>,
}

#[derive(Clone, Copy)]
pub struct StopOptions {
    pub grace: Duration,
    pub step: Duration,
}

impl Default for StopOptions {
    fn default() -> Self {
        Self { grace: Duration::from_millis(6000), step: Duration::from_millis(200) }
    }
}

struct Inner {
    repo: ProfileRepository,
    /// Perfiles abiertos, en el orden de la lista.
    running: Vec<String>,
    activity: Vec<ActivityEntry>,
    seq: u64,
    candidates: Option<Vec<BrowserCandidate>>,
    /// PID que devolvió el lanzamiento; respaldo cuando el lock no trae PID (Windows).
    launched_pids: HashMap<String, u32>,
}

pub struct SiloService {
    inner: Mutex<Inner>,
    poll_lock: Mutex<()>,
    polling_active: AtomicBool,
    profiles_dir: PathBuf,
    platform: Platform,
    env: HashMap<String, String>,
    detect: Box<dyn DetectDeps>,
    running: Box<dyn RunningDeps>,
    launch: LaunchFn,
    now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    emit: Emit,
    recheck_after_open: Option<Duration>,
}

fn host_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => {
            let mut host = u.host_str().unwrap_or_default().to_string();
            if let Some(port) = u.port() {
                host.push_str(&format!(":{port}"));
            }
            format!("{host}{}", u.path()).trim_end_matches('/').to_string()
        }
        Err(_) => url.to_string(),
    }
}

/// Validación laxa de id de perfil (solo forma de UUID) para no salir de la carpeta de perfiles.
fn looks_like_uuid(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

impl SiloService {
    pub fn new(d: ServiceDeps) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                repo: d.repo,
                running: vec![],
                activity: vec![],
                seq: 0,
                candidates: None,
                launched_pids: HashMap::new(),
            }),
            poll_lock: Mutex::new(()),
            polling_active: AtomicBool::new(false),
            profiles_dir: d.profiles_dir,
            platform: d.platform,
            env: d.env,
            detect: d.detect,
            running: d.running,
            launch: d.launch,
            now: d.now,
            emit: d.emit,
            recheck_after_open: d.recheck_after_open,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Un pánico en otro hilo no debe dejar la app sin datos: se sigue con el estado que hay.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /* ---------- Lectura ---------- */

    pub fn snapshot(&self) -> Snapshot {
        Self::snap(&self.lock())
    }

    fn snap(i: &Inner) -> Snapshot {
        Snapshot { profiles: i.repo.list(), groups: i.repo.groups(), running: i.running.clone() }
    }

    pub fn activity(&self) -> Vec<ActivityEntry> {
        self.lock().activity.clone()
    }

    /// Carpeta de datos del perfil. Rechaza ids que no sean UUID para no salir de `profiles_dir`.
    pub fn profile_dir(&self, id: &str) -> Result<PathBuf> {
        if !looks_like_uuid(id) {
            return Err(SiloError::validation("Id de perfil no válido."));
        }
        Ok(self.profiles_dir.join(id))
    }

    fn mkdir(dir: &Path) -> Result<()> {
        crate::store::private_dir(dir)
            .map_err(|e| SiloError::internal(format!("No se pudo crear {}: {e}", dir.display())))
    }

    /* ---------- Perfiles ---------- */

    pub fn create(&self, input: ProfileInput) -> Result<Profile> {
        let mut i = self.lock();
        let p = i.repo.create(input)?;
        Self::mkdir(&self.profile_dir(&p.id)?)?;
        self.log(&mut i, ActivityKind::Created, &p, "creado");
        self.changed(&i);
        Ok(p)
    }

    pub fn update(&self, id: &str, patch: ProfilePatch) -> Result<Profile> {
        let mut i = self.lock();
        let p = i.repo.update(id, patch)?;
        self.changed(&i);
        Ok(p)
    }

    pub fn duplicate(&self, id: &str) -> Result<Profile> {
        let mut i = self.lock();
        let p = i.repo.duplicate(id)?;
        Self::mkdir(&self.profile_dir(&p.id)?)?;
        self.log(&mut i, ActivityKind::Created, &p, "creado como copia, sin sesión");
        self.changed(&i);
        Ok(p)
    }

    pub fn move_to(&self, ids: &[String], group_id: Option<String>) -> Result<()> {
        let mut i = self.lock();
        i.repo.move_to_group(ids, group_id)?;
        self.changed(&i);
        Ok(())
    }

    pub fn remove(&self, id: &str, wipe_data: bool) -> Result<()> {
        let mut i = self.lock();
        let p = i.repo.get(id)?;
        let dir = self.profile_dir(id)?;
        if is_profile_running(&dir, self.running.as_ref()) {
            return Err(SiloError::new(
                ErrorCode::ProfileRunning,
                format!("Cierra Chrome de «{}» para eliminarlo.", p.name),
            ));
        }
        i.repo.remove(id)?;
        i.running.retain(|x| x != id);
        if wipe_data {
            if !dir.starts_with(&self.profiles_dir) || dir == self.profiles_dir {
                return Err(SiloError::internal("Ruta fuera de la carpeta de perfiles."));
            }
            match fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(SiloError::internal(format!("No se pudo borrar la carpeta: {e}"))),
            }
        }
        let detail = if wipe_data { "eliminado y su carpeta borrada" } else { "eliminado; la carpeta se conservó" };
        self.log(&mut i, ActivityKind::Deleted, &p, detail);
        self.changed(&i);
        Ok(())
    }

    pub fn create_group(&self, name: &str) -> Result<Group> {
        let mut i = self.lock();
        let g = i.repo.create_group(name)?;
        self.changed(&i);
        Ok(g)
    }

    pub fn remove_group(&self, id: &str) -> Result<()> {
        let mut i = self.lock();
        i.repo.remove_group(id)?;
        self.changed(&i);
        Ok(())
    }

    /* ---------- Abrir ---------- */

    /// Abre el perfil. Devuelve `"window"` si ya estaba abierto y se pidió otra ventana.
    pub fn open(self: &Arc<Self>, id: &str) -> Result<&'static str> {
        let browser = self.browser_state(false).selected.ok_or_else(|| {
            SiloError::new(ErrorCode::NoBrowser, "No hay un navegador configurado. Elige uno en Ajustes.")
        })?;
        let mut i = self.lock();
        let p = i.repo.get(id)?;
        let dir = self.profile_dir(id)?;
        let already = is_profile_running(&dir, self.running.as_ref());
        Self::mkdir(&dir)?;
        if !already {
            if let Err(e) = seed_preferences(&dir, &p.name) {
                eprintln!("[open] no se pudo sembrar Preferences: {e}");
            }
        }
        // Con el perfil abierto, el Chrome existente recibe el lanzamiento y abre otra ventana.
        let args = build_args(&dir, if already { &[] } else { &p.tabs }, already);
        match (self.launch)(&browser.path, &args) {
            Ok(pid) => {
                if let (false, Some(pid)) = (already, pid) {
                    i.launched_pids.insert(id.to_string(), pid);
                }
            }
            Err(e) => {
                let msg = format!("No se pudo abrir {}: {e}", browser.name);
                self.log(&mut i, ActivityKind::Error, &p, &msg);
                return Err(SiloError::new(ErrorCode::LaunchFailed, msg));
            }
        }
        i.repo.mark_opened(id)?;
        if !i.running.iter().any(|x| x == id) {
            i.running.push(id.to_string());
        }
        let detail = if already {
            "nueva ventana".to_string()
        } else if p.tabs.len() > 1 {
            format!("abierto con {} pestañas", p.tabs.len())
        } else if let Some(t) = p.tabs.first() {
            format!("abierto en {}", host_of(t))
        } else {
            "abierto".to_string()
        };
        let kind = if already { ActivityKind::Window } else { ActivityKind::Opened };
        self.log(&mut i, kind, &p, &detail);
        self.changed(&i);
        drop(i);
        // Si Chrome no llegó a arrancar, el sondeo lo corrige.
        if let Some(wait) = self.recheck_after_open {
            let me = Arc::clone(self);
            thread::spawn(move || {
                thread::sleep(wait);
                me.poll();
            });
        }
        Ok(if already { "window" } else { "launched" })
    }

    /* ---------- Navegador ---------- */

    pub fn browser_state(&self, refresh: bool) -> BrowserState {
        let cached = self.lock().candidates.clone();
        let candidates = match cached {
            Some(c) if !refresh => c,
            // Detectar puede tardar (--version): se hace sin bloquear el resto.
            _ => {
                let c = detect_browsers(self.platform, &self.env, self.detect.as_ref());
                self.lock().candidates = Some(c.clone());
                c
            }
        };
        let chosen = self.lock().repo.settings().browser_path;
        let mut selected: Option<BrowserCandidate> = None;
        if let Some(chosen) = chosen {
            selected = candidates.iter().find(|c| c.found && c.path == chosen).cloned();
            // Lo guardado en silo.json se revisa igual que al elegirlo.
            if selected.is_none()
                && self.detect.is_executable(&chosen)
                && custom_browser_allowed(self.platform, &chosen)
            {
                let name = basename(&chosen);
                let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
                selected = Some(BrowserCandidate {
                    id: "custom".into(),
                    name: name.to_string(),
                    path: chosen.clone(),
                    version: self.detect.version(&chosen),
                    found: true,
                    warning: None,
                });
            }
        }
        let selected = selected.or_else(|| candidates.iter().find(|c| c.found).cloned());
        let mut list = candidates;
        if let Some(s) = selected.as_ref().filter(|s| s.id == "custom") {
            list.push(s.clone());
        }
        BrowserState { candidates: list, selected }
    }

    pub fn select_browser(&self, path: &str) -> Result<BrowserState> {
        if !self.detect.is_executable(path) {
            return Err(SiloError::new(ErrorCode::InvalidBrowser, "El archivo no existe o no es ejecutable."));
        }
        let known = self.lock().candidates.as_ref().is_some_and(|c| c.iter().any(|c| c.path == path));
        if !known && !custom_browser_allowed(self.platform, path) {
            return Err(SiloError::new(
                ErrorCode::InvalidBrowser,
                "Elige el ejecutable de Chrome, Chromium, Brave o Edge.",
            ));
        }
        self.lock().repo.set_browser_path(Some(path.to_string()))?;
        Ok(self.browser_state(false))
    }

    /* ---------- Cerrar ---------- */

    /// Detiene el navegador de todos los perfiles abiertos (al salir de la app).
    pub fn close_all(&self, opts: StopOptions) -> StopResult {
        self.poll();
        let ids = self.lock().running.clone();
        self.stop_profiles(&ids, opts)
    }

    /// Detiene por completo el Chrome de los perfiles indicados. Primero SIGTERM (Chrome guarda
    /// la sesión y cierra solo); los que sigan vivos tras `grace` se fuerzan con SIGKILL.
    pub fn stop_profiles(&self, ids: &[String], opts: StopOptions) -> StopResult {
        self.poll();
        struct Target {
            p: Profile,
            dir: PathBuf,
            pid: Option<u32>,
        }
        let mut targets: Vec<Target> = vec![];
        {
            let i = self.lock();
            let mut seen = HashSet::new();
            for id in ids {
                if !seen.insert(id) || !i.running.contains(id) {
                    continue;
                }
                let (Ok(p), Ok(dir)) = (i.repo.get(id), self.profile_dir(id)) else { continue };
                // El PID del lanzamiento (Windows) solo vale si sigue siendo un navegador: pudo reutilizarse.
                let launched = i.launched_pids.get(id).copied().filter(|&p| self.running.is_browser(p));
                let pid = lock_pid(&dir, self.running.as_ref()).or(launched);
                targets.push(Target { p, dir, pid });
            }
        }
        if targets.is_empty() {
            return StopResult { closed: 0, forced: 0, failed: vec![] };
        }
        let send = |pid: u32, sig: Signal| {
            // Si ya terminó, el error no importa.
            let _ = self.running.signal(pid, sig);
        };
        for t in &targets {
            if let Some(pid) = t.pid {
                send(pid, Signal::Term);
            }
        }
        let still_open = || -> Vec<usize> {
            (0..targets.len()).filter(|&k| is_profile_running(&targets[k].dir, self.running.as_ref())).collect()
        };
        let mut open = still_open();
        let mut waited = Duration::ZERO;
        while !open.is_empty() && waited < opts.grace {
            thread::sleep(opts.step);
            waited += opts.step;
            open = still_open();
        }
        let mut forced: HashSet<String> = HashSet::new();
        if !open.is_empty() {
            for &k in &open {
                if let Some(pid) = targets[k].pid {
                    // Se vuelve a comprobar: en la espera el proceso pudo terminar y su PID reutilizarse.
                    if !self.running.is_browser(pid) {
                        continue;
                    }
                    send(pid, Signal::Kill);
                    forced.insert(targets[k].p.id.clone());
                }
            }
            thread::sleep(opts.grace.min(Duration::from_millis(1000)));
            open = still_open();
        }
        let failed: HashSet<String> = open.iter().map(|&k| targets[k].p.id.clone()).collect();
        let mut i = self.lock();
        for t in &targets {
            i.launched_pids.remove(&t.p.id);
            if failed.contains(&t.p.id) {
                self.log(&mut i, ActivityKind::Error, &t.p, "no se pudo detener Chrome");
                continue;
            }
            // Se registra aquí (y se saca de `running`) para que el sondeo no lo anote otra vez.
            i.running.retain(|x| x != &t.p.id);
            let detail = if forced.contains(&t.p.id) { "detenido (cierre forzado)" } else { "detenido" };
            self.log(&mut i, ActivityKind::Closed, &t.p, detail);
        }
        self.changed(&i);
        StopResult {
            closed: targets.len() - failed.len(),
            forced: forced.iter().filter(|id| !failed.contains(*id)).count(),
            failed: open.iter().map(|&k| targets[k].p.name.clone()).collect(),
        }
    }

    /* ---------- Estado abierto/cerrado ---------- */

    /// Sondea cada `every` en un hilo propio hasta `stop_polling`.
    pub fn start_polling(self: &Arc<Self>, every: Duration) {
        self.polling_active.store(true, Ordering::SeqCst);
        let me = Arc::clone(self);
        thread::spawn(move || {
            while me.polling_active.load(Ordering::SeqCst) {
                me.poll();
                thread::sleep(every);
            }
        });
    }

    pub fn stop_polling(&self) {
        self.polling_active.store(false, Ordering::SeqCst);
    }

    pub fn poll(&self) {
        // Un sondeo a la vez; si ya hay uno en curso, este no hace falta.
        let Ok(_guard) = self.poll_lock.try_lock() else { return };
        let profiles = self.lock().repo.list();
        let next: Vec<String> = profiles
            .iter()
            .filter(|p| self.profile_dir(&p.id).is_ok_and(|d| is_profile_running(&d, self.running.as_ref())))
            .map(|p| p.id.clone())
            .collect();
        let mut i = self.lock();
        let mut diff = next.len() != i.running.len();
        for p in &profiles {
            let was = i.running.contains(&p.id);
            let is = next.contains(&p.id);
            if was != is {
                diff = true;
            }
            if was && !is {
                self.log(&mut i, ActivityKind::Closed, p, "Chrome cerrado");
            }
        }
        i.running = next;
        if diff {
            self.changed(&i);
        }
    }

    /* ---------- Interno ---------- */

    pub fn log_system(&self, kind: ActivityKind, detail: &str) {
        let mut i = self.lock();
        self.push(&mut i, kind, None, String::new(), detail);
    }

    fn log(&self, i: &mut Inner, kind: ActivityKind, p: &Profile, detail: &str) {
        self.push(i, kind, Some(p.id.clone()), p.name.clone(), detail);
    }

    fn push(&self, i: &mut Inner, kind: ActivityKind, profile_id: Option<String>, profile_name: String, detail: &str) {
        i.seq += 1;
        let entry = ActivityEntry {
            id: i.seq,
            at: iso((self.now)()),
            kind,
            profile_id,
            profile_name,
            detail: detail.to_string(),
        };
        i.activity.insert(0, entry.clone());
        i.activity.truncate(200);
        (self.emit)(ServiceEvent::Activity(entry));
    }

    fn changed(&self, i: &Inner) {
        (self.emit)(ServiceEvent::State(Self::snap(i)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::{input, make_repo};
    use serde_json::json;
    use std::io;

    /// Chrome falso: cada carpeta abierta tiene un PID; SIGTERM la cierra salvo que sea «terca».
    #[derive(Default)]
    struct World {
        running_dirs: HashSet<PathBuf>,
        pids: HashMap<PathBuf, u32>,
        stubborn: HashSet<PathBuf>,
        /// PIDs que están vivos pero ya no son Chrome (lock que quedó tras un cierre brusco).
        not_browser: HashSet<u32>,
        signals: Vec<(u32, Signal)>,
        present: HashSet<String>,
        launched: Vec<(String, Vec<String>)>,
        events: Vec<ServiceEvent>,
    }

    type W = Arc<Mutex<World>>;

    fn pid_of(w: &mut World, d: &Path) -> u32 {
        let n = w.pids.len() as u32;
        *w.pids.entry(d.to_path_buf()).or_insert(1000 + n)
    }

    struct FakeRunning(W);
    impl RunningDeps for FakeRunning {
        fn platform(&self) -> Platform {
            Platform::Linux
        }
        fn hostname(&self) -> String {
            "h".into()
        }
        fn readlink(&self, p: &Path) -> io::Result<String> {
            let d = p.parent().unwrap();
            let mut w = self.0.lock().unwrap();
            if w.running_dirs.contains(d) {
                Ok(format!("h-{}", pid_of(&mut w, d)))
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        }
        fn exists(&self, _: &Path) -> bool {
            false
        }
        fn is_browser(&self, pid: u32) -> bool {
            !self.0.lock().unwrap().not_browser.contains(&pid)
        }
        fn signal(&self, pid: u32, sig: Signal) -> io::Result<()> {
            let mut w = self.0.lock().unwrap();
            w.signals.push((pid, sig));
            let d = w.pids.iter().find(|(_, v)| **v == pid).map(|(k, _)| k.clone());
            if let Some(d) = d {
                if sig == Signal::Kill || !w.stubborn.contains(&d) {
                    w.running_dirs.remove(&d);
                }
            }
            Ok(())
        }
    }

    struct FakeDetect(W);
    impl DetectDeps for FakeDetect {
        fn is_executable(&self, p: &str) -> bool {
            self.0.lock().unwrap().present.contains(p)
        }
        fn version(&self, _: &str) -> Option<String> {
            Some("131.0".into())
        }
    }

    struct Setup {
        service: Arc<SiloService>,
        w: W,
        profiles_dir: PathBuf,
        _dir: tempfile::TempDir,
    }

    fn setup(browsers: &[&str]) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let profiles_dir = dir.path().join("profiles");
        let w: W = Arc::new(Mutex::new(World {
            present: browsers.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }));
        let (wl, we) = (w.clone(), w.clone());
        let service = SiloService::new(ServiceDeps {
            repo: make_repo(dir.path()),
            profiles_dir: profiles_dir.clone(),
            platform: Platform::Linux,
            env: HashMap::new(),
            detect: Box::new(FakeDetect(w.clone())),
            running: Box::new(FakeRunning(w.clone())),
            launch: Box::new(move |bin, args| {
                wl.lock().unwrap().launched.push((bin.to_string(), args.to_vec()));
                Ok(Some(1))
            }),
            now: Box::new(Utc::now),
            emit: Box::new(move |e| we.lock().unwrap().events.push(e)),
            recheck_after_open: None,
        });
        Setup { service, w, profiles_dir, _dir: dir }
    }

    fn default_setup() -> Setup {
        setup(&["/usr/bin/google-chrome-stable"])
    }

    fn trabajo() -> ProfileInput {
        input(json!({"name": "Trabajo", "color": "azul", "emoji": "💼", "tabs": ["https://mail.google.com"]}))
    }

    fn named(name: &str) -> ProfileInput {
        ProfileInput { name: name.into(), ..trabajo() }
    }

    fn activity(w: &W) -> Vec<ActivityEntry> {
        w.lock()
            .unwrap()
            .events
            .iter()
            .filter_map(|e| match e {
                ServiceEvent::Activity(a) => Some(a.clone()),
                _ => None,
            })
            .collect()
    }

    const FAST: StopOptions = StopOptions { grace: Duration::from_millis(100), step: Duration::from_millis(20) };

    #[test]
    fn crear_crea_la_carpeta_y_registra_actividad() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        assert!(s.profiles_dir.join(&p.id).is_dir());
        let kinds: Vec<_> = activity(&s.w).iter().map(|a| a.kind).collect();
        assert_eq!(kinds, vec![ActivityKind::Created]);
    }

    #[test]
    fn abrir_lanza_chrome_con_su_carpeta_y_pestanas() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        assert_eq!(s.service.open(&p.id).unwrap(), "launched");
        let w = s.w.lock().unwrap();
        assert_eq!(w.launched[0].0, "/usr/bin/google-chrome-stable");
        assert_eq!(
            w.launched[0].1,
            vec![
                format!("--user-data-dir={}", s.profiles_dir.join(&p.id).display()),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                "https://mail.google.com".into(),
            ]
        );
        drop(w);
        let snap = s.service.snapshot();
        assert!(snap.profiles[0].last_opened_at.is_some());
        assert_eq!(snap.running, vec![p.id]);
    }

    #[test]
    fn abrir_pasa_todas_las_pestanas_en_orden() {
        let s = default_setup();
        let tabs = vec![
            "https://ads.google.com".to_string(),
            "https://analytics.google.com".to_string(),
            "https://mail.google.com".to_string(),
        ];
        let p = s.service.create(ProfileInput { tabs: tabs.clone(), ..trabajo() }).unwrap();
        s.service.open(&p.id).unwrap();
        assert_eq!(s.w.lock().unwrap().launched[0].1[3..], tabs[..]);
        assert_eq!(activity(&s.w).last().unwrap().detail, "abierto con 3 pestañas");
    }

    #[test]
    fn sin_pestanas_abre_sin_url() {
        let s = default_setup();
        let p = s.service.create(ProfileInput { tabs: vec![], ..trabajo() }).unwrap();
        s.service.open(&p.id).unwrap();
        assert_eq!(s.w.lock().unwrap().launched[0].1.len(), 3);
    }

    #[test]
    fn si_ya_esta_abierto_pide_otra_ventana() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        s.w.lock().unwrap().running_dirs.insert(s.profiles_dir.join(&p.id));
        assert_eq!(s.service.open(&p.id).unwrap(), "window");
        let args = s.w.lock().unwrap().launched[0].1.clone();
        assert!(args.contains(&"--new-window".to_string()));
        assert!(!args.contains(&"https://mail.google.com".to_string()));
    }

    #[test]
    fn sin_navegador_devuelve_no_browser() {
        let s = setup(&[]);
        let p = s.service.create(trabajo()).unwrap();
        assert_eq!(s.service.open(&p.id).unwrap_err().code, ErrorCode::NoBrowser);
    }

    #[test]
    fn no_elimina_un_perfil_abierto_y_con_wipe_borra_la_carpeta() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        let dir = s.profiles_dir.join(&p.id);
        fs::write(dir.join("Cookies"), "x").unwrap();
        s.w.lock().unwrap().running_dirs.insert(dir.clone());
        assert_eq!(s.service.remove(&p.id, true).unwrap_err().code, ErrorCode::ProfileRunning);
        s.w.lock().unwrap().running_dirs.remove(&dir);
        s.service.remove(&p.id, true).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn eliminar_sin_wipe_conserva_la_carpeta() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        s.service.remove(&p.id, false).unwrap();
        assert!(s.profiles_dir.join(&p.id).is_dir());
        assert!(s.service.snapshot().profiles.is_empty());
    }

    #[test]
    fn el_sondeo_detecta_cuando_chrome_se_cierra() {
        let s = default_setup();
        let p = s.service.create(trabajo()).unwrap();
        s.w.lock().unwrap().running_dirs.insert(s.profiles_dir.join(&p.id));
        s.service.poll();
        assert_eq!(s.service.snapshot().running, vec![p.id.clone()]);
        let before = activity(&s.w).len();
        s.w.lock().unwrap().running_dirs.clear();
        s.service.poll();
        assert!(s.service.snapshot().running.is_empty());
        let kinds: Vec<_> = activity(&s.w)[before..].iter().map(|a| a.kind).collect();
        assert_eq!(kinds, vec![ActivityKind::Closed]);
    }

    #[test]
    fn elegir_navegador_acepta_chromium_y_rechaza_otros() {
        let s = setup(&[]);
        {
            let mut w = s.w.lock().unwrap();
            w.present.insert("/opt/thorium/thorium-browser".into());
            w.present.insert("/bin/ls".into());
        }
        let st = s.service.select_browser("/opt/thorium/thorium-browser").unwrap();
        let sel = st.selected.unwrap();
        assert_eq!((sel.id.as_str(), sel.path.as_str()), ("custom", "/opt/thorium/thorium-browser"));
        assert_eq!(s.service.select_browser("/bin/ls").unwrap_err().code, ErrorCode::InvalidBrowser);
        assert_eq!(s.service.select_browser("/no/existe").unwrap_err().code, ErrorCode::InvalidBrowser);
    }

    #[test]
    fn rechaza_ids_que_salen_de_la_carpeta() {
        let s = default_setup();
        assert!(s.service.profile_dir("../../etc").unwrap_err().message.contains("no válido"));
    }

    #[test]
    fn cerrar_todo_envia_sigterm_a_cada_abierto() {
        let s = default_setup();
        let a = s.service.create(trabajo()).unwrap();
        let b = s.service.create(named("Personal")).unwrap();
        let c = s.service.create(named("Cerrado")).unwrap();
        let (da, db, dc) = (s.profiles_dir.join(&a.id), s.profiles_dir.join(&b.id), s.profiles_dir.join(&c.id));
        s.w.lock().unwrap().running_dirs.extend([da.clone(), db.clone()]);
        let r = s.service.close_all(StopOptions { grace: Duration::from_millis(400), step: Duration::from_millis(20) });
        assert_eq!(r, StopResult { closed: 2, forced: 0, failed: vec![] });
        let mut w = s.w.lock().unwrap();
        let (pa, pb, pc) = (pid_of(&mut w, &da), pid_of(&mut w, &db), pid_of(&mut w, &dc));
        assert_eq!(w.signals, vec![(pa, Signal::Term), (pb, Signal::Term)]);
        assert!(!w.signals.iter().any(|(p, _)| *p == pc));
        drop(w);
        assert!(s.service.snapshot().running.is_empty());
    }

    #[test]
    fn si_no_responde_a_sigterm_lo_fuerza() {
        let s = default_setup();
        let a = s.service.create(trabajo()).unwrap();
        let d = s.profiles_dir.join(&a.id);
        {
            let mut w = s.w.lock().unwrap();
            w.running_dirs.insert(d.clone());
            w.stubborn.insert(d);
        }
        assert_eq!(s.service.close_all(FAST), StopResult { closed: 1, forced: 1, failed: vec![] });
        let sigs: Vec<_> = s.w.lock().unwrap().signals.iter().map(|(_, s)| *s).collect();
        assert_eq!(sigs, vec![Signal::Term, Signal::Kill]);
    }

    #[test]
    fn sin_perfiles_abiertos_no_envia_senales() {
        let s = default_setup();
        s.service.create(trabajo()).unwrap();
        assert_eq!(s.service.close_all(StopOptions::default()), StopResult { closed: 0, forced: 0, failed: vec![] });
        assert!(s.w.lock().unwrap().signals.is_empty());
    }

    #[test]
    fn detener_un_perfil_cierra_solo_ese_y_lo_registra_una_vez() {
        let s = default_setup();
        let a = s.service.create(trabajo()).unwrap();
        let b = s.service.create(named("Personal")).unwrap();
        let (da, db) = (s.profiles_dir.join(&a.id), s.profiles_dir.join(&b.id));
        s.w.lock().unwrap().running_dirs.extend([da.clone(), db]);
        s.service.poll();
        let before = activity(&s.w).len();
        let r = s.service.stop_profiles(
            std::slice::from_ref(&a.id),
            StopOptions { grace: Duration::from_millis(200), step: Duration::from_millis(20) },
        );
        assert_eq!(r, StopResult { closed: 1, forced: 0, failed: vec![] });
        let pa = pid_of(&mut s.w.lock().unwrap(), &da);
        assert_eq!(s.w.lock().unwrap().signals, vec![(pa, Signal::Term)]);
        assert_eq!(s.service.snapshot().running, vec![b.id]);
        s.service.poll();
        let log: Vec<String> =
            activity(&s.w)[before..].iter().map(|e| format!("{:?}:{}:{}", e.kind, e.profile_name, e.detail)).collect();
        assert_eq!(log, vec!["Closed:Trabajo:detenido"]);
    }

    #[test]
    fn un_lock_huerfano_con_pid_ajeno_no_cuenta_ni_recibe_senales() {
        let s = default_setup();
        let a = s.service.create(trabajo()).unwrap();
        let d = s.profiles_dir.join(&a.id);
        {
            let mut w = s.w.lock().unwrap();
            w.running_dirs.insert(d.clone());
            let pid = pid_of(&mut w, &d);
            w.not_browser.insert(pid);
        }
        s.service.poll();
        assert!(s.service.snapshot().running.is_empty());
        assert_eq!(s.service.close_all(FAST), StopResult { closed: 0, forced: 0, failed: vec![] });
        assert!(s.service.remove(&a.id, false).is_ok());
        assert!(s.w.lock().unwrap().signals.is_empty());
    }

    #[test]
    fn detener_un_perfil_cerrado_no_hace_nada() {
        let s = default_setup();
        let a = s.service.create(trabajo()).unwrap();
        assert_eq!(s.service.stop_profiles(&[a.id], FAST), StopResult { closed: 0, forced: 0, failed: vec![] });
        assert!(s.w.lock().unwrap().signals.is_empty());
    }

    #[test]
    fn host_como_en_la_interfaz() {
        assert_eq!(host_of("https://ads.google.com/x/"), "ads.google.com/x");
        assert_eq!(host_of("https://mail.google.com"), "mail.google.com");
    }
}
