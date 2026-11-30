//! Perfiles, grupos y ajustes sobre un `FileStore`. Cada escritura persiste antes de devolver.

use std::collections::HashSet;
use std::path::PathBuf;

use chrono::{DateTime, Utc};

use crate::model::{
    group_name, iso, ErrorCode, Group, Profile, ProfileInput, ProfilePatch, Result, Settings, SiloError, StoreData,
    COLOR_IDS,
};
use crate::store::FileStore;

pub type Clock = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;
pub type UuidFn = Box<dyn Fn() -> String + Send + Sync>;

pub struct ProfileRepository {
    store: FileStore,
    data: StoreData,
    now: Clock,
    uuid: UuidFn,
}

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl ProfileRepository {
    /// Carga el archivo. Devuelve también la ruta del respaldo si estaba dañado.
    pub fn open(store: FileStore) -> std::io::Result<(Self, Option<PathBuf>)> {
        Self::open_with(store, Box::new(Utc::now), Box::new(|| uuid::Uuid::new_v4().to_string()))
    }

    pub fn open_with(store: FileStore, now: Clock, uuid: UuidFn) -> std::io::Result<(Self, Option<PathBuf>)> {
        let loaded = store.load()?;
        Ok((Self { store, data: loaded.data, now, uuid }, loaded.recovered_from))
    }

    pub fn list(&self) -> Vec<Profile> {
        self.data.profiles.clone()
    }

    pub fn groups(&self) -> Vec<Group> {
        self.data.groups.clone()
    }

    pub fn settings(&self) -> Settings {
        self.data.settings.clone()
    }

    pub fn get(&self, id: &str) -> Result<Profile> {
        self.data
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| SiloError::new(ErrorCode::NotFound, "El perfil no existe."))
    }

    fn assert_unique_name(&self, name: &str, except: Option<&str>) -> Result<()> {
        let k = key(name);
        if self.data.profiles.iter().any(|p| Some(p.id.as_str()) != except && key(&p.name) == k) {
            return Err(SiloError::new(
                ErrorCode::DuplicateName,
                format!("Ya tienes un perfil llamado «{}».", name.trim()),
            ));
        }
        Ok(())
    }

    fn assert_group(&self, group_id: Option<&str>) -> Result<()> {
        if let Some(g) = group_id {
            if !self.data.groups.iter().any(|x| x.id == g) {
                return Err(SiloError::new(ErrorCode::NotFound, "El grupo no existe."));
            }
        }
        Ok(())
    }

    fn commit(&mut self, next: StoreData) -> Result<()> {
        self.store.save(&next).map_err(|e| SiloError::internal(format!("No se pudo guardar silo.json: {e}")))?;
        self.data = next;
        Ok(())
    }

    pub fn create(&mut self, v: ProfileInput) -> Result<Profile> {
        self.assert_unique_name(&v.name, None)?;
        self.assert_group(v.group_id.as_deref())?;
        let profile = Profile {
            id: (self.uuid)(),
            name: v.name,
            color: v.color,
            emoji: v.emoji,
            notes: v.notes,
            group_id: v.group_id,
            tabs: v.tabs,
            created_at: iso((self.now)()),
            last_opened_at: None,
        };
        let mut next = self.data.clone();
        next.profiles.push(profile.clone());
        self.commit(next)?;
        Ok(profile)
    }

    pub fn update(&mut self, id: &str, patch: ProfilePatch) -> Result<Profile> {
        let mut p = self.get(id)?;
        if let Some(name) = &patch.name {
            self.assert_unique_name(name, Some(id))?;
        }
        if let Some(g) = &patch.group_id {
            self.assert_group(g.as_deref())?;
        }
        patch.apply(&mut p);
        let mut next = self.data.clone();
        for x in &mut next.profiles {
            if x.id == id {
                *x = p.clone();
            }
        }
        self.commit(next)?;
        Ok(p)
    }

    pub fn remove(&mut self, id: &str) -> Result<Profile> {
        let p = self.get(id)?;
        let mut next = self.data.clone();
        next.profiles.retain(|x| x.id != id);
        self.commit(next)?;
        Ok(p)
    }

    /// Copia la configuración con un nombre libre. La sesión no se copia.
    pub fn duplicate(&mut self, id: &str) -> Result<Profile> {
        let src = self.get(id)?;
        let base: String = truncate_js(&format!("{} (copia)", src.name), 40);
        let mut name = base.clone();
        let mut i = 2;
        while self.data.profiles.iter().any(|p| key(&p.name) == key(&name)) {
            name = format!("{} {i}", truncate_js(&base, 36));
            i += 1;
        }
        self.create(ProfileInput {
            name,
            color: src.color,
            emoji: src.emoji,
            notes: src.notes,
            group_id: src.group_id,
            tabs: src.tabs,
        })
    }

    pub fn mark_opened(&mut self, id: &str) -> Result<()> {
        self.get(id)?;
        let at = iso((self.now)());
        let mut next = self.data.clone();
        for p in &mut next.profiles {
            if p.id == id {
                p.last_opened_at = Some(at.clone());
            }
        }
        self.commit(next)
    }

    pub fn move_to_group(&mut self, ids: &[String], group_id: Option<String>) -> Result<()> {
        self.assert_group(group_id.as_deref())?;
        let set: HashSet<&String> = ids.iter().collect();
        let mut next = self.data.clone();
        for p in &mut next.profiles {
            if set.contains(&p.id) {
                p.group_id = group_id.clone();
            }
        }
        self.commit(next)
    }

    pub fn create_group(&mut self, raw: &str) -> Result<Group> {
        let name = group_name(raw)?;
        if self.data.groups.iter().any(|g| key(&g.name) == key(&name)) {
            return Err(SiloError::new(ErrorCode::DuplicateName, format!("Ya existe el grupo «{name}».")));
        }
        let color = COLOR_IDS[(self.data.groups.len() + 4) % COLOR_IDS.len()].to_string();
        let group = Group { id: (self.uuid)(), name, color };
        let mut next = self.data.clone();
        next.groups.push(group.clone());
        self.commit(next)?;
        Ok(group)
    }

    /// Borra el grupo; sus perfiles quedan sin grupo.
    pub fn remove_group(&mut self, id: &str) -> Result<()> {
        self.assert_group(Some(id))?;
        let mut next = self.data.clone();
        next.groups.retain(|g| g.id != id);
        for p in &mut next.profiles {
            if p.group_id.as_deref() == Some(id) {
                p.group_id = None;
            }
        }
        self.commit(next)
    }

    pub fn set_browser_path(&mut self, path: Option<String>) -> Result<Settings> {
        let mut next = self.data.clone();
        next.settings.browser_path = path;
        self.commit(next)?;
        Ok(self.data.settings.clone())
    }
}

/// Recorta a `max` unidades UTF-16 sin partir un carácter, como `String.slice` sobre texto normal.
fn truncate_js(s: &str, max: usize) -> String {
    let mut n = 0;
    let mut out = String::new();
    for c in s.chars() {
        n += c.len_utf16();
        if n > max {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    /// Repositorio sobre un directorio temporal, con uuid y reloj deterministas.
    pub fn make_repo(dir: &std::path::Path) -> ProfileRepository {
        let n = Arc::new(AtomicU64::new(0));
        let t = Arc::new(AtomicU64::new(0));
        let start = DateTime::parse_from_rfc3339("2026-11-08T13:00:00.000Z").unwrap().with_timezone(&Utc);
        let (repo, _) = ProfileRepository::open_with(
            FileStore::new(dir.join("silo.json")),
            Box::new(move || start + chrono::Duration::minutes(t.fetch_add(1, Ordering::SeqCst) as i64 + 1)),
            Box::new(move || format!("00000000-0000-4000-8000-{:012}", n.fetch_add(1, Ordering::SeqCst) + 1)),
        )
        .unwrap();
        repo
    }

    pub fn input(v: serde_json::Value) -> ProfileInput {
        ProfileInput::parse(&v).unwrap()
    }

    #[test]
    fn crea_con_defaults_y_persiste() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let p = repo.create(input(json!({"name": "  Trabajo  ", "color": "azul", "emoji": "💼"}))).unwrap();
        assert_eq!(p.name, "Trabajo");
        assert_eq!(p.notes, "");
        assert_eq!(p.group_id, None);
        assert!(p.tabs.is_empty());
        assert_eq!(p.last_opened_at, None);
        let (again, _) = ProfileRepository::open(FileStore::new(d.path().join("silo.json"))).unwrap();
        assert_eq!(again.list(), vec![p]);
    }

    #[test]
    fn rechaza_vacios_y_duplicados() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        repo.create(input(json!({"name": "Trabajo", "color": "azul", "emoji": "💼"}))).unwrap();
        let e = ProfileInput::parse(&json!({"name": "   ", "color": "azul", "emoji": "💼"})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
        let e = repo.create(input(json!({"name": "TRABAJO", "color": "azul", "emoji": "💼"}))).unwrap_err();
        assert_eq!(e.code, ErrorCode::DuplicateName);
    }

    #[test]
    fn valida_pestanas() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let e = ProfileInput::parse(
            &json!({"name": "A", "color": "azul", "emoji": "💼", "tabs": ["https://ok.test", "javascript:alert(1)"]}),
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
        let many: Vec<String> = (0..11).map(|i| format!("https://t{i}.test")).collect();
        let e = ProfileInput::parse(&json!({"name": "A", "color": "azul", "emoji": "💼", "tabs": many})).unwrap_err();
        assert_eq!(e.message, "Máximo 10 pestañas.");
        let tabs = vec!["https://ads.google.com".to_string(), "https://analytics.google.com".to_string()];
        let ok = repo.create(input(json!({"name": "B", "color": "azul", "emoji": "💼", "tabs": tabs}))).unwrap();
        assert_eq!(ok.tabs, tabs);
        assert_eq!(repo.duplicate(&ok.id).unwrap().tabs, tabs);
    }

    #[test]
    fn update_cambia_solo_lo_enviado() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let p = repo
            .create(input(json!({"name": "Personal", "color": "azul", "emoji": "💼", "notes": "Gmail", "tabs": ["https://mail.google.com"]})))
            .unwrap();
        let patch = ProfilePatch::parse(json!({"color": "salvia"}).as_object().unwrap()).unwrap();
        let u = repo.update(&p.id, patch).unwrap();
        assert_eq!((u.name.as_str(), u.notes.as_str(), u.color.as_str()), ("Personal", "Gmail", "salvia"));
        assert_eq!(u.tabs, vec!["https://mail.google.com".to_string()]);
        let e = ProfilePatch::parse(json!({"name": ""}).as_object().unwrap()).unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
    }

    #[test]
    fn renombrar_a_si_mismo_con_otras_mayusculas() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let p = repo.create(input(json!({"name": "cliente", "color": "azul", "emoji": "💼"}))).unwrap();
        let patch = ProfilePatch::parse(json!({"name": "Cliente"}).as_object().unwrap()).unwrap();
        assert_eq!(repo.update(&p.id, patch).unwrap().name, "Cliente");
    }

    #[test]
    fn duplica_sin_sesion_y_con_nombre_libre() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let p = repo.create(input(json!({"name": "Ventas", "color": "azul", "emoji": "💼", "notes": "n"}))).unwrap();
        repo.mark_opened(&p.id).unwrap();
        let c1 = repo.duplicate(&p.id).unwrap();
        let c2 = repo.duplicate(&p.id).unwrap();
        assert_eq!(c1.name, "Ventas (copia)");
        assert_eq!(c1.notes, "n");
        assert_eq!(c1.last_opened_at, None);
        assert_eq!(c2.name, "Ventas (copia) 2");
        assert_ne!(c1.id, p.id);
    }

    #[test]
    fn grupos_crear_mover_y_borrar() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let g = repo.create_group("Clientes").unwrap();
        assert_eq!(repo.create_group("clientes").unwrap_err().code, ErrorCode::DuplicateName);
        let a = repo.create(input(json!({"name": "A", "color": "azul", "emoji": "💼"}))).unwrap();
        let b = repo.create(input(json!({"name": "B", "color": "azul", "emoji": "💼"}))).unwrap();
        repo.move_to_group(&[a.id.clone(), b.id.clone()], Some(g.id.clone())).unwrap();
        assert!(repo.list().iter().all(|p| p.group_id.as_deref() == Some(g.id.as_str())));
        let e = repo.move_to_group(std::slice::from_ref(&a.id), Some("no-existe".into())).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        repo.remove_group(&g.id).unwrap();
        assert!(repo.groups().is_empty());
        assert!(repo.list().iter().all(|p| p.group_id.is_none()));
    }

    #[test]
    fn mark_opened_y_remove() {
        let d = tempfile::tempdir().unwrap();
        let mut repo = make_repo(d.path());
        let p = repo.create(input(json!({"name": "X", "color": "azul", "emoji": "💼"}))).unwrap();
        repo.mark_opened(&p.id).unwrap();
        assert!(repo.get(&p.id).unwrap().last_opened_at.is_some());
        repo.remove(&p.id).unwrap();
        assert!(repo.get(&p.id).unwrap_err().message.contains("no existe"));
    }
}
