//! Canales que llama la interfaz. Mismo contrato que `src/shared/ipc.ts`: cada canal recibe un
//! arreglo de argumentos y responde `{ ok: true, data }` o `{ ok: false, error: { code, message } }`.
//! El renderer no es de confianza: los argumentos se validan aquí.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::model::{ProfileInput, ProfilePatch, Result, SiloError};
use crate::service::{SiloService, StopOptions};

/// Lo que depende de la ventana o del sistema: diálogos, abrir carpetas, salir.
pub trait Host: Send + Sync {
    fn reveal(&self, path: &std::path::Path) -> Result<()>;
    fn open_url(&self, url: &str) -> Result<()>;
    /// Diálogo para elegir el ejecutable del navegador. `None` si se canceló.
    fn pick_browser(&self) -> Option<String>;
    fn info(&self) -> Value;
    fn profiles_dir(&self) -> std::path::PathBuf;
    fn quit(&self);
    fn zoom(&self, how: &str);
}

const CHROME_DOWNLOAD: &str = "https://www.google.com/chrome/";

fn bad() -> SiloError {
    SiloError::validation("Argumentos no válidos.")
}

struct Args(Vec<Value>);

impl Args {
    fn new(v: Value, min: usize, max: usize) -> Result<Self> {
        match v {
            Value::Array(a) if (min..=max).contains(&a.len()) => Ok(Self(a)),
            Value::Null if min == 0 => Ok(Self(vec![])),
            _ => Err(bad()),
        }
    }
    fn get(&self, i: usize) -> &Value {
        self.0.get(i).unwrap_or(&Value::Null)
    }
    fn id(&self, i: usize) -> Result<String> {
        match self.get(i).as_str() {
            Some(s) if (1..=64).contains(&s.len()) => Ok(s.to_string()),
            _ => Err(bad()),
        }
    }
    fn ids(&self, i: usize, min: usize) -> Result<Vec<String>> {
        let a = self.get(i).as_array().ok_or_else(bad)?;
        if a.len() < min || a.len() > 1000 {
            return Err(bad());
        }
        a.iter()
            .map(|v| match v.as_str() {
                Some(s) if (1..=64).contains(&s.len()) => Ok(s.to_string()),
                _ => Err(bad()),
            })
            .collect()
    }
}

fn to_value<T: serde::Serialize>(v: T) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| SiloError::internal(e.to_string()))
}

pub fn dispatch(svc: &Arc<SiloService>, host: &dyn Host, channel: &str, raw: Value) -> Result<Value> {
    match channel {
        "profiles:snapshot" => {
            Args::new(raw, 0, 0)?;
            to_value(svc.snapshot())
        }
        "profiles:create" => {
            let a = Args::new(raw, 1, 1)?;
            to_value(svc.create(ProfileInput::parse(a.get(0))?)?)
        }
        "profiles:update" => {
            let a = Args::new(raw, 2, 2)?;
            let id = a.id(0)?;
            let patch = ProfilePatch::parse(a.get(1).as_object().ok_or_else(bad)?)?;
            to_value(svc.update(&id, patch)?)
        }
        "profiles:remove" => {
            let a = Args::new(raw, 2, 2)?;
            let id = a.id(0)?;
            let wipe = a.get(1).get("wipeData").and_then(Value::as_bool).ok_or_else(bad)?;
            svc.remove(&id, wipe)?;
            Ok(Value::Null)
        }
        "profiles:duplicate" => {
            let a = Args::new(raw, 1, 1)?;
            to_value(svc.duplicate(&a.id(0)?)?)
        }
        "profiles:move" => {
            let a = Args::new(raw, 2, 2)?;
            let ids = a.ids(0, 0)?;
            let group = if a.get(1).is_null() { None } else { Some(a.id(1)?) };
            svc.move_to(&ids, group)?;
            Ok(Value::Null)
        }
        "profiles:open" => {
            let a = Args::new(raw, 1, 1)?;
            Ok(json!({ "mode": svc.open(&a.id(0)?)? }))
        }
        "profiles:stop" => {
            let a = Args::new(raw, 1, 1)?;
            to_value(svc.stop_profiles(&a.ids(0, 1)?, StopOptions::default()))
        }
        "profiles:reveal" => {
            let a = Args::new(raw, 1, 1)?;
            let dir = svc.profile_dir(&a.id(0)?)?;
            std::fs::create_dir_all(&dir).map_err(|e| SiloError::internal(e.to_string()))?;
            host.reveal(&dir)?;
            Ok(Value::Null)
        }
        "groups:create" => {
            let a = Args::new(raw, 1, 1)?;
            let name = a.get(0).as_str().filter(|s| s.len() <= 256).ok_or_else(bad)?;
            to_value(svc.create_group(name)?)
        }
        "groups:remove" => {
            let a = Args::new(raw, 1, 1)?;
            svc.remove_group(&a.id(0)?)?;
            Ok(Value::Null)
        }
        "browsers:state" => {
            let a = Args::new(raw, 0, 1)?;
            let refresh = match a.get(0) {
                Value::Null => false,
                Value::Bool(b) => *b,
                _ => return Err(bad()),
            };
            to_value(svc.browser_state(refresh))
        }
        "browsers:select" => {
            let a = Args::new(raw, 1, 1)?;
            let path = a.get(0).as_str().filter(|s| !s.is_empty() && s.len() <= 4096).ok_or_else(bad)?;
            to_value(svc.select_browser(path)?)
        }
        "browsers:pick" => {
            Args::new(raw, 0, 0)?;
            match host.pick_browser() {
                None => Ok(Value::Null),
                Some(path) => to_value(svc.select_browser(&app_binary(&path))?),
            }
        }
        "app:info" => {
            Args::new(raw, 0, 0)?;
            Ok(host.info())
        }
        "app:revealData" => {
            Args::new(raw, 0, 0)?;
            host.reveal(&host.profiles_dir())?;
            Ok(Value::Null)
        }
        "app:downloadChrome" => {
            Args::new(raw, 0, 0)?;
            host.open_url(CHROME_DOWNLOAD)?;
            Ok(Value::Null)
        }
        "app:quit" => {
            Args::new(raw, 0, 0)?;
            host.quit();
            Ok(Value::Null)
        }
        "app:zoom" => {
            let a = Args::new(raw, 1, 1)?;
            match a.get(0).as_str() {
                Some(how @ ("in" | "out" | "reset")) => host.zoom(how),
                _ => return Err(bad()),
            }
            Ok(Value::Null)
        }
        "activity:list" => {
            Args::new(raw, 0, 0)?;
            to_value(svc.activity())
        }
        _ => Err(bad()),
    }
}

/// En macOS se puede elegir el `.app`: se usa su binario.
pub fn app_binary(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if let Some(stem) = trimmed.strip_suffix(".app") {
        let name = crate::browser::basename(stem);
        return format!("{trimmed}/Contents/MacOS/{name}");
    }
    path.to_string()
}

/// Respuesta envuelta para que el error llegue con código al renderer.
pub fn envelope(r: Result<Value>) -> Value {
    match r {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binario_dentro_del_app() {
        assert_eq!(
            app_binary("/Applications/Google Chrome.app"),
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
        );
        assert_eq!(app_binary("/usr/bin/chromium"), "/usr/bin/chromium");
    }

    #[test]
    fn sobre_con_codigo() {
        let e = envelope(Err(SiloError::validation("x")));
        assert_eq!(e, json!({"ok": false, "error": {"code": "VALIDATION", "message": "x"}}));
        assert_eq!(envelope(Ok(json!(1))), json!({"ok": true, "data": 1}));
    }

    #[test]
    fn argumentos() {
        assert!(Args::new(json!([]), 0, 0).is_ok());
        assert!(Args::new(json!(["a"]), 0, 0).is_err());
        assert!(Args::new(json!([]), 0, 1).unwrap().get(0).is_null());
        let a = Args::new(json!([["x", 1]]), 1, 1).unwrap();
        assert!(a.ids(0, 1).is_err());
    }
}
