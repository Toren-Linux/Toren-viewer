//! Where the reader stopped in long documents and videos.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The oldest ones are forgotten.
const MOST: usize = 300;

fn file() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("toren-viewer/places.json"))
}

fn all(file: &Path) -> BTreeMap<String, Value> {
    fs::read_to_string(file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// A page and the part of it above the window, or the seconds of a video.
pub fn get(path: &Path) -> Option<f64> {
    get_in(&file()?, path)
}

/// None forgets the place.
pub fn set(path: &Path, at: Option<f64>) {
    if let Some(file) = file() {
        set_in(&file, path, at);
    }
}

fn get_in(file: &Path, path: &Path) -> Option<f64> {
    all(file).get(path.to_str()?)?["at"].as_f64().filter(|a| a.is_finite() && *a > 0.0)
}

fn set_in(file: &Path, path: &Path, at: Option<f64>) {
    let Some(name) = path.to_str() else { return };
    let mut places = all(file);
    let when = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    match at {
        Some(at) => {
            places.insert(name.into(), json!({ "at": at, "when": when }));
        }
        None if places.remove(name).is_none() => return,
        None => {}
    }
    while places.len() > MOST {
        let age = |v: &Value| v["when"].as_f64().unwrap_or(0.0);
        let Some(oldest) = places.iter().min_by(|a, b| age(a.1).total_cmp(&age(b.1))).map(|p| p.0.clone()) else { break };
        places.remove(&oldest);
    }
    // written beside it first: a full disk must not cost the old places
    let part = file.with_extension(format!("{}.part", std::process::id()));
    let _ = file.parent().map(fs::create_dir_all);
    if fs::write(&part, serde_json::to_string(&places).unwrap_or_default()).and_then(|_| fs::rename(&part, file)).is_err() {
        let _ = fs::remove_file(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_kept_forgotten_and_limited() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("deep/places.json");
        set_in(&file, Path::new("/a.pdf"), Some(4.5));
        assert_eq!(get_in(&file, Path::new("/a.pdf")), Some(4.5));
        assert_eq!(get_in(&file, Path::new("/b.pdf")), None);
        for i in 0..MOST {
            set_in(&file, Path::new(&format!("/{i}")), Some(1.0));
        }
        assert_eq!(get_in(&file, Path::new("/a.pdf")), None);
        set_in(&file, Path::new("/5"), None);
        assert_eq!(all(&file).len(), MOST - 1);
        fs::write(&file, "damaged").unwrap();
        assert_eq!(get_in(&file, Path::new("/6")), None);
    }
}
