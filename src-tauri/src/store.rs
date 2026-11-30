//! `silo.json`: lectura validada, migración del schema 1 y escritura atómica.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{normalize_store, StoreData, SCHEMA_VERSION, TAB_PRESETS};

pub struct LoadResult {
    pub data: StoreData,
    /// Ruta del respaldo si el archivo estaba dañado y se apartó.
    pub recovered_from: Option<PathBuf>,
}

/// Schema 1: `start` era una sola página. Schema 2: `tabs` es la lista de URLs.
fn start_to_tabs(start: Option<&Value>) -> Vec<Value> {
    let Some(Value::Object(s)) = start else { return vec![] };
    let kind = s.get("kind").and_then(Value::as_str);
    if kind == Some("custom") {
        return match s.get("url").and_then(Value::as_str).map(str::trim) {
            Some(u) if !u.is_empty() => vec![Value::String(u.to_string())],
            _ => vec![],
        };
    }
    TAB_PRESETS
        .iter()
        .find(|(id, _)| Some(*id) == kind)
        .map(|(_, url)| vec![Value::String((*url).to_string())])
        .unwrap_or_default()
}

/// Lleva datos de versiones anteriores a `SCHEMA_VERSION`. Un archivo sin versión se trata como la 1.
/// Devuelve `true` si cambió algo.
pub fn migrate(raw: Value) -> (Value, bool) {
    let Value::Object(mut data) = raw else { return (raw, false) };
    let is_v1 = match data.get("schemaVersion") {
        None => true,
        Some(v) => v.as_u64() == Some(1),
    };
    if !is_v1 {
        return (Value::Object(data), false);
    }
    if let Some(Value::Array(profiles)) = data.get_mut("profiles") {
        for p in profiles.iter_mut() {
            if let Value::Object(o) = p {
                if o.contains_key("tabs") {
                    continue;
                }
                let start = o.remove("start");
                o.insert("tabs".into(), Value::Array(start_to_tabs(start.as_ref())));
            }
        }
    }
    data.insert("schemaVersion".into(), Value::from(SCHEMA_VERSION));
    (Value::Object(data), true)
}

pub struct FileStore {
    pub path: PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        let mut s = self.path.clone().into_os_string();
        s.push(suffix);
        PathBuf::from(s)
    }

    /// Lee y valida el archivo. Si no existe, arranca vacío.
    /// Si no parsea o no cumple el schema, lo renombra a `.bak` y arranca vacío.
    pub fn load(&self) -> io::Result<LoadResult> {
        let text = match fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(LoadResult { data: StoreData::empty(), recovered_from: None })
            }
            Err(e) => return Err(e),
        };
        let parsed = serde_json::from_str::<Value>(&text).ok().and_then(|raw| {
            let (migrated, changed) = migrate(raw);
            let data = serde_json::from_value::<StoreData>(migrated).ok()?;
            normalize_store(data).ok().map(|d| (d, changed))
        });
        match parsed {
            Some((data, changed)) => {
                // La primera escritura reemplaza el archivo: antes se guarda el original, una sola vez.
                if changed {
                    if let Err(e) = self.keep_original(&text) {
                        eprintln!("[store] no se pudo guardar la copia previa a la migración: {e}");
                    }
                }
                Ok(LoadResult { data, recovered_from: None })
            }
            None => {
                let backup = self.sibling(".bak");
                fs::rename(&self.path, &backup)?;
                Ok(LoadResult { data: StoreData::empty(), recovered_from: Some(backup) })
            }
        }
    }

    /// Copia del archivo previo a una migración: `silo.json` → `silo.v1.json`. No pisa una copia anterior.
    fn keep_original(&self, text: &str) -> io::Result<()> {
        let name = self.path.file_name().and_then(|n| n.to_str()).unwrap_or("silo.json");
        let stem = name.strip_suffix(".json").unwrap_or(name);
        let copy = self.path.with_file_name(format!("{stem}.v1.json"));
        if copy.exists() {
            return Ok(());
        }
        fs::write(copy, text)
    }

    /// Escritura atómica: temporal + rename. Quien llama serializa las escrituras.
    pub fn save(&self, data: &StoreData) -> io::Result<()> {
        let valid = normalize_store(data.clone())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("datos no válidos: {e}")))?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.sibling(".tmp");
        let json = serde_json::to_string_pretty(&valid).map_err(io::Error::other)?;
        write_private(&tmp, json.as_bytes())?;
        fs::rename(&tmp, &self.path)
    }
}

/// Crea la carpeta (y las que falten) y la deja solo para el usuario (700 en macOS y Linux).
/// Dentro van las sesiones de Chrome: otros usuarios del equipo no deben poder listarlas.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Escribe un archivo legible solo por el usuario (600 en macOS y Linux).
fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}

pub fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn arranca_vacio_si_no_existe() {
        let d = tmp();
        let r = FileStore::new(d.path().join("silo.json")).load().unwrap();
        assert_eq!(r.data, StoreData::empty());
        assert!(r.recovered_from.is_none());
    }

    #[test]
    fn guarda_y_vuelve_a_leer() {
        let d = tmp();
        let path = d.path().join("sub").join("silo.json");
        let mut data = StoreData::empty();
        data.settings.browser_path = Some("/usr/bin/chromium".into());
        FileStore::new(&path).save(&data).unwrap();
        assert_eq!(FileStore::new(&path).load().unwrap().data, data);
        // Mismo formato que JSON.stringify(data, null, 2).
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("{\n  \"schemaVersion\": 2,"));
    }

    #[test]
    fn respalda_un_json_roto() {
        let d = tmp();
        let path = d.path().join("silo.json");
        fs::write(&path, "{ esto no es json").unwrap();
        let r = FileStore::new(&path).load().unwrap();
        assert_eq!(r.data, StoreData::empty());
        let bak = d.path().join("silo.json.bak");
        assert_eq!(r.recovered_from.as_deref(), Some(bak.as_path()));
        assert_eq!(fs::read_to_string(bak).unwrap(), "{ esto no es json");
        assert!(!path.exists());
    }

    #[test]
    fn respalda_un_json_que_no_cumple_el_schema() {
        let d = tmp();
        let path = d.path().join("silo.json");
        fs::write(
            &path,
            json!({"schemaVersion": 1, "profiles": [{"id": "x"}], "groups": [], "settings": {}}).to_string(),
        )
        .unwrap();
        let r = FileStore::new(&path).load().unwrap();
        assert!(r.recovered_from.is_some());
        assert!(r.data.profiles.is_empty());
    }

    #[test]
    fn migra_un_archivo_sin_version() {
        let (v, changed) = migrate(json!({"profiles": []}));
        assert!(changed);
        assert_eq!(v, json!({"profiles": [], "schemaVersion": 2}));
    }

    fn v1_profile(n: u32, name: &str, start: Value) -> Value {
        json!({
            "id": format!("00000000-0000-4000-8000-{n:012}"),
            "name": name, "color": "azul", "emoji": "💼", "notes": "", "groupId": null,
            "start": start, "createdAt": "2026-11-01T00:00:00.000Z", "lastOpenedAt": null
        })
    }

    fn v1() -> Value {
        json!({
            "schemaVersion": 1,
            "profiles": [
                v1_profile(1, "Nueva", json!({"kind": "newtab"})),
                v1_profile(2, "Correo", json!({"kind": "gmail"})),
                v1_profile(3, "Drive", json!({"kind": "drive"})),
                v1_profile(4, "Agenda", json!({"kind": "calendar"})),
                v1_profile(5, "Ads", json!({"kind": "custom", "url": "https://ads.google.com"})),
            ],
            "groups": [],
            "settings": {"browserPath": "/usr/bin/chromium"}
        })
    }

    #[test]
    fn migra_el_schema_1() {
        let d = tmp();
        let path = d.path().join("silo.json");
        let text = v1().to_string();
        fs::write(&path, &text).unwrap();
        let r = FileStore::new(&path).load().unwrap();
        assert!(r.recovered_from.is_none());
        assert_eq!(r.data.schema_version, 2);
        assert_eq!(r.data.settings.browser_path.as_deref(), Some("/usr/bin/chromium"));
        let tabs: Vec<Vec<String>> = r.data.profiles.iter().map(|p| p.tabs.clone()).collect();
        assert_eq!(
            tabs,
            vec![
                vec![],
                vec!["https://mail.google.com".to_string()],
                vec!["https://drive.google.com".to_string()],
                vec!["https://calendar.google.com".to_string()],
                vec!["https://ads.google.com".to_string()],
            ]
        );
        // El original queda en silo.v1.json y no se pisa después.
        let copy = d.path().join("silo.v1.json");
        assert_eq!(fs::read_to_string(&copy).unwrap(), text);
        FileStore::new(&path).save(&r.data).unwrap();
        fs::write(&copy, "intacto").unwrap();
        FileStore::new(&path).load().unwrap();
        fs::write(&path, &text).unwrap();
        FileStore::new(&path).load().unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), "intacto");
    }

    #[cfg(unix)]
    #[test]
    fn carpetas_y_archivo_solo_para_el_usuario() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp();
        let dir = d.path().join("datos");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        private_dir(&dir.join("profiles").join("x")).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("profiles").join("x")), 0o700);
        FileStore::new(dir.join("silo.json")).save(&StoreData::empty()).unwrap();
        assert_eq!(mode(&dir.join("silo.json")), 0o600);
    }

    #[test]
    fn el_schema_actual_no_genera_copia() {
        let d = tmp();
        let path = d.path().join("silo.json");
        FileStore::new(&path).save(&StoreData::empty()).unwrap();
        FileStore::new(&path).load().unwrap();
        assert!(!d.path().join("silo.v1.json").exists());
    }
}
