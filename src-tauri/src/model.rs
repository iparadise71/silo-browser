//! Tipos persistidos en `silo.json` y su validación. Equivale a los schemas que antes vivían en
//! `src/shared/model.ts` con Zod: mismos límites, mismos mensajes y mismo orden de claves.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Versión del archivo de datos. Sube cuando cambia la forma de `StoreData`.
pub const SCHEMA_VERSION: u32 = 2;

/// Máximo de pestañas de inicio por perfil.
pub const MAX_TABS: usize = 10;

/// Ids de color guardados en `silo.json`. No cambian aunque cambie el tono en la interfaz.
pub const COLOR_IDS: [&str; 8] = ["petroleo", "azul", "lavanda", "rosa", "arcilla", "mostaza", "salvia", "piedra"];

/// Atajos de pestaña. Los ids coinciden con el `start.kind` del schema 1.
pub const TAB_PRESETS: [(&str, &str); 3] = [
    ("gmail", "https://mail.google.com"),
    ("drive", "https://drive.google.com"),
    ("calendar", "https://calendar.google.com"),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub color: String,
    pub emoji: String,
    pub notes: String,
    pub group_id: Option<String>,
    pub tabs: Vec<String>,
    pub created_at: String,
    pub last_opened_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Ruta del ejecutable elegido. `None` = el primero detectado.
    pub browser_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreData {
    pub schema_version: u32,
    pub profiles: Vec<Profile>,
    pub groups: Vec<Group>,
    pub settings: Settings,
}

impl StoreData {
    pub fn empty() -> Self {
        Self { schema_version: SCHEMA_VERSION, profiles: vec![], groups: vec![], settings: Settings::default() }
    }
}

/* ---------- Errores ---------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    Validation,
    NotFound,
    DuplicateName,
    ProfileRunning,
    NoBrowser,
    LaunchFailed,
    InvalidBrowser,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SiloError {
    pub code: ErrorCode,
    pub message: String,
}

impl SiloError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Validation, message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

impl std::fmt::Display for SiloError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for SiloError {}

pub type Result<T> = std::result::Result<T, SiloError>;

/* ---------- Navegadores, estado y eventos (solo salida) ---------- */

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrowserCandidate {
    pub id: String,
    pub name: String,
    pub path: String,
    pub version: Option<String>,
    pub found: bool,
    /// Aviso para el usuario, por ejemplo Chromium en snap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrowserState {
    pub candidates: Vec<BrowserCandidate>,
    pub selected: Option<BrowserCandidate>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    pub profiles: Vec<Profile>,
    pub groups: Vec<Group>,
    pub running: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivityKind {
    Opened,
    Window,
    Closed,
    Created,
    Deleted,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub id: u64,
    pub at: String,
    pub kind: ActivityKind,
    pub profile_id: Option<String>,
    /// Nombre del perfil en el momento del evento (sobrevive si se elimina).
    pub profile_name: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StopResult {
    pub closed: usize,
    pub forced: usize,
    pub failed: Vec<String>,
}

/* ---------- Validación ---------- */

/// Longitud como la cuenta JavaScript (unidades UTF-16): los límites del schema original.
pub fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// UUID con versión 1–8 y variante RFC, como `z.uuid()`.
pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, c) in b.iter().enumerate() {
        let ok = match i {
            8 | 13 | 18 | 23 => *c == b'-',
            14 => (b'1'..=b'8').contains(c),
            19 => matches!(c.to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b'),
            _ => c.is_ascii_hexdigit(),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Fecha ISO 8601 en UTC con `Z`, como `z.iso.datetime()`.
pub fn is_iso_datetime(s: &str) -> bool {
    s.ends_with('Z') && chrono::DateTime::parse_from_rfc3339(s).is_ok()
}

/// Ahora en el formato de `Date.toISOString()`: `2026-11-08T13:00:00.000Z`.
pub fn iso(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

const URL_MESSAGE: &str = "URL no válida: usa http:// o https://";

/// Devuelve la URL recortada si es http(s) con un dominio que tiene punto.
pub fn valid_tab(raw: &str) -> Option<String> {
    let v = raw.trim();
    if js_len(v) > 2048 {
        return None;
    }
    let u = url::Url::parse(v).ok()?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return None;
    }
    if !u.host_str().is_some_and(|h| h.contains('.')) {
        return None;
    }
    Some(v.to_string())
}

fn tabs_from(v: &Value) -> Result<Vec<String>> {
    let arr = v.as_array().ok_or_else(|| SiloError::validation("Datos no válidos."))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| SiloError::validation(URL_MESSAGE))?;
        out.push(valid_tab(s).ok_or_else(|| SiloError::validation(URL_MESSAGE))?);
    }
    if out.len() > MAX_TABS {
        return Err(SiloError::validation(format!("Máximo {MAX_TABS} pestañas.")));
    }
    Ok(out)
}

fn name_from(v: &Value) -> Result<String> {
    let s = v.as_str().ok_or_else(|| SiloError::validation("Escribe un nombre."))?.trim();
    if s.is_empty() {
        return Err(SiloError::validation("Escribe un nombre."));
    }
    if js_len(s) > 40 {
        return Err(SiloError::validation("Máximo 40 caracteres."));
    }
    Ok(s.to_string())
}

fn color_from(v: &Value) -> Result<String> {
    match v.as_str() {
        Some(c) if COLOR_IDS.contains(&c) => Ok(c.to_string()),
        _ => Err(SiloError::validation("Color no válido.")),
    }
}

fn emoji_from(v: &Value) -> Result<String> {
    match v.as_str() {
        Some(e) if (1..=16).contains(&js_len(e)) => Ok(e.to_string()),
        _ => Err(SiloError::validation("Ícono no válido.")),
    }
}

fn notes_from(v: &Value) -> Result<String> {
    match v.as_str() {
        Some(n) if js_len(n.trim()) <= 500 => Ok(n.trim().to_string()),
        Some(_) => Err(SiloError::validation("Máximo 500 caracteres en notas.")),
        None => Err(SiloError::validation("Notas no válidas.")),
    }
}

fn group_id_from(v: &Value) -> Result<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        _ => Err(SiloError::validation("Grupo no válido.")),
    }
}

/// Datos de un perfil nuevo, ya validados y con los valores por defecto aplicados.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileInput {
    pub name: String,
    pub color: String,
    pub emoji: String,
    pub notes: String,
    pub group_id: Option<String>,
    pub tabs: Vec<String>,
}

impl ProfileInput {
    pub fn parse(v: &Value) -> Result<Self> {
        let o = v.as_object().ok_or_else(|| SiloError::validation("Datos no válidos."))?;
        let need = |k: &str| o.get(k).ok_or_else(|| SiloError::validation("Datos no válidos."));
        Ok(Self {
            name: name_from(o.get("name").unwrap_or(&Value::Null))?,
            color: color_from(need("color")?)?,
            emoji: emoji_from(need("emoji")?)?,
            notes: o.get("notes").map(notes_from).transpose()?.unwrap_or_default(),
            group_id: o.get("groupId").map(group_id_from).transpose()?.flatten(),
            tabs: o.get("tabs").map(tabs_from).transpose()?.unwrap_or_default(),
        })
    }
}

/// Cambios a un perfil: solo las claves enviadas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfilePatch {
    pub name: Option<String>,
    pub color: Option<String>,
    pub emoji: Option<String>,
    pub notes: Option<String>,
    pub group_id: Option<Option<String>>,
    pub tabs: Option<Vec<String>>,
}

impl ProfilePatch {
    pub fn parse(o: &Map<String, Value>) -> Result<Self> {
        Ok(Self {
            name: o.get("name").map(name_from).transpose()?,
            color: o.get("color").map(color_from).transpose()?,
            emoji: o.get("emoji").map(emoji_from).transpose()?,
            notes: o.get("notes").map(notes_from).transpose()?,
            group_id: o.get("groupId").map(group_id_from).transpose()?,
            tabs: o.get("tabs").map(tabs_from).transpose()?,
        })
    }

    pub fn apply(self, p: &mut Profile) {
        if let Some(v) = self.name {
            p.name = v;
        }
        if let Some(v) = self.color {
            p.color = v;
        }
        if let Some(v) = self.emoji {
            p.emoji = v;
        }
        if let Some(v) = self.notes {
            p.notes = v;
        }
        if let Some(v) = self.group_id {
            p.group_id = v;
        }
        if let Some(v) = self.tabs {
            p.tabs = v;
        }
    }
}

pub fn group_name(raw: &str) -> Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(SiloError::validation("Escribe un nombre."));
    }
    if js_len(s) > 24 {
        return Err(SiloError::validation("Máximo 24 caracteres."));
    }
    Ok(s.to_string())
}

/// Valida un archivo leído de disco y lo normaliza (recorta nombres, notas y URLs) como hacía Zod.
pub fn normalize_store(mut d: StoreData) -> std::result::Result<StoreData, String> {
    if d.schema_version != SCHEMA_VERSION {
        return Err("schemaVersion".into());
    }
    for p in &mut d.profiles {
        let bad = |what: &str| format!("perfil {}: {what}", p.id);
        if !is_uuid(&p.id) {
            return Err(bad("id"));
        }
        p.name = name_from(&Value::String(p.name.clone())).map_err(|_| bad("name"))?;
        color_from(&Value::String(p.color.clone())).map_err(|_| bad("color"))?;
        emoji_from(&Value::String(p.emoji.clone())).map_err(|_| bad("emoji"))?;
        if js_len(&p.notes) > 500 {
            return Err(bad("notes"));
        }
        let tabs: Vec<Value> = p.tabs.iter().cloned().map(Value::String).collect();
        p.tabs = tabs_from(&Value::Array(tabs)).map_err(|_| bad("tabs"))?;
        if !is_iso_datetime(&p.created_at) {
            return Err(bad("createdAt"));
        }
        if p.last_opened_at.as_deref().is_some_and(|t| !is_iso_datetime(t)) {
            return Err(bad("lastOpenedAt"));
        }
    }
    for g in &mut d.groups {
        if !is_uuid(&g.id) {
            return Err(format!("grupo {}: id", g.id));
        }
        g.name = group_name(&g.name).map_err(|_| format!("grupo {}: name", g.id))?;
        color_from(&Value::String(g.color.clone())).map_err(|_| format!("grupo {}: color", g.id))?;
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uuid_estricto() {
        assert!(is_uuid("00000000-0000-4000-8000-000000000001"));
        assert!(is_uuid("3f2b8c1e-9a4d-4c3b-b2a1-0e9f8d7c6b5a"));
        assert!(!is_uuid("00000000-0000-0000-0000-000000000001"));
        assert!(!is_uuid("../../etc"));
    }

    #[test]
    fn urls_de_pestana() {
        assert_eq!(valid_tab("  https://mail.google.com "), Some("https://mail.google.com".into()));
        assert_eq!(valid_tab("javascript:alert(1)"), None);
        assert_eq!(valid_tab("https://localhost"), None);
        assert_eq!(valid_tab("ftp://a.test"), None);
    }

    #[test]
    fn input_con_defaults() {
        let p = ProfileInput::parse(&json!({"name": "  Trabajo ", "color": "azul", "emoji": "💼"})).unwrap();
        assert_eq!(p.name, "Trabajo");
        assert_eq!(p.notes, "");
        assert_eq!(p.group_id, None);
        assert!(p.tabs.is_empty());
        let e = ProfileInput::parse(&json!({"name": "A", "color": "fucsia", "emoji": "x"})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
    }

    #[test]
    fn fechas_iso() {
        assert!(is_iso_datetime("2026-11-08T13:00:00.000Z"));
        assert!(!is_iso_datetime("2026-11-08T13:00:00+02:00"));
        assert!(!is_iso_datetime("ayer"));
    }
}
