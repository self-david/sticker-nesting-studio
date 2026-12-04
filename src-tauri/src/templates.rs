//! Saved sheet settings: paper, margins, cut lines, colours and the area a copy
//! gets. A sheet can be reopened with one click instead of tuning the panel
//! again, and the same layout can be reused for the next sheet of stickers.
//!
//! The list lives in `plantillas.json` inside the library folder, next to
//! `ai.json` and `publish.json`, so it travels with a copied library.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Template {
    id: String,
    name: String,
    updated_at: i64,
    /// The sheet settings, kept exactly as the webview sent them.
    settings: serde_json::Value,
}

/// What the sheet panel lists: the name and when it was last saved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInfo {
    pub id: String,
    pub name: String,
    pub updated_at: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn path(root: &Path) -> PathBuf {
    root.join("plantillas.json")
}

fn read(root: &Path) -> Vec<Template> {
    fs::read_to_string(path(root))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Template>>(&text).ok())
        .unwrap_or_default()
}

fn write(root: &Path, list: &[Template]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
    fs::write(path(root), text).map_err(|e| format!("No se pudieron guardar las plantillas: {e}"))
}

/// Every saved template, most recently saved first.
pub fn list(root: &Path) -> Result<Vec<TemplateInfo>, String> {
    let mut list: Vec<TemplateInfo> = read(root)
        .into_iter()
        .map(|made| TemplateInfo {
            id: made.id,
            name: made.name,
            updated_at: made.updated_at,
        })
        .collect();
    list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(list)
}

/// Saves the settings under that name. An empty id adds a template; otherwise
/// the one with that id is overwritten and keeps its name.
pub fn save(
    root: &Path,
    id: Option<&str>,
    name: &str,
    settings: serde_json::Value,
) -> Result<TemplateInfo, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("Falta el nombre de la plantilla".into());
    }
    let mut list = read(root);
    let at = now_ms();
    let found = id
        .filter(|id| !id.is_empty())
        .and_then(|id| list.iter().position(|made| made.id == id));
    let kept = match found {
        Some(index) => {
            list[index].name = clean.to_string();
            list[index].settings = settings;
            list[index].updated_at = at;
            list[index].clone()
        }
        None => {
            let made = Template {
                id: uuid::Uuid::new_v4().to_string(),
                name: clean.to_string(),
                updated_at: at,
                settings,
            };
            list.push(made.clone());
            made
        }
    };
    write(root, &list)?;
    Ok(TemplateInfo {
        id: kept.id,
        name: kept.name,
        updated_at: kept.updated_at,
    })
}

/// The settings of one template, as the JSON the webview sent.
pub fn open(root: &Path, id: &str) -> Result<serde_json::Value, String> {
    read(root)
        .into_iter()
        .find(|made| made.id == id)
        .map(|made| made.settings)
        .ok_or_else(|| "Esa plantilla ya no existe".to_string())
}

/// Removes one template; returns how many were removed.
pub fn delete(root: &Path, id: &str) -> Result<usize, String> {
    let mut list = read(root);
    let before = list.len();
    list.retain(|made| made.id != id);
    let removed = before - list.len();
    if removed > 0 {
        write(root, &list)?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sns-templates-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn saves_lists_and_reopens_the_settings() {
        let dir = temp_dir("roundtrip");
        let settings = serde_json::json!({ "paper": "a4", "marginMm": 8.0 });

        let made = save(&dir, None, "  A4 fina  ", settings.clone()).unwrap();
        assert_eq!(made.name, "A4 fina");

        let opened = open(&dir, &made.id).unwrap();
        assert_eq!(opened, settings);

        // Saving again under the same id overwrites it instead of adding one.
        let again = save(&dir, Some(&made.id), "A4 fina 2", settings).unwrap();
        assert_eq!(again.id, made.id);
        assert_eq!(list(&dir).unwrap().len(), 1);

        assert_eq!(delete(&dir, &made.id).unwrap(), 1);
        assert!(list(&dir).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_template_without_a_name() {
        let dir = temp_dir("noname");
        assert!(save(&dir, None, "   ", serde_json::json!({})).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
