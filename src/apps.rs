//! Finds another registered app for a file and launches it with gio.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const VIEWER_DESKTOP: &str = "org.toren.viewer.desktop";
const VIEWER_BIN: &str = "toren-viewer";

pub fn other_app(mime: &str) -> Option<PathBuf> {
    other_app_in(mime, &config_dirs(), &app_dirs())
}

/// Queries the file's MIME type and launches another app. Intended to run off the UI thread.
pub fn open_other(path: &Path, is_text: bool) -> Result<(), String> {
    let out = Command::new("xdg-mime")
        .args(["query", "filetype"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "xdg-mime is not installed".to_string()
            } else {
                format!("Could not check the file type: {e}")
            }
        })?;
    if !out.status.success() {
        return Err("Could not check the file type".into());
    }
    let mime = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if mime.is_empty() {
        return Err("Could not check the file type".into());
    }
    let desktop = other_app(&mime)
        .or_else(|| (is_text && mime != "text/plain").then(|| other_app("text/plain")).flatten())
        .ok_or_else(|| "No other app opens this kind of file".to_string())?;
    let mut child = Command::new("gio")
        .arg("launch")
        .arg(&desktop)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                "gio is not installed".to_string()
            } else {
                format!("Could not launch the app: {e}")
            }
        })?;
    let status = child.wait().map_err(|e| format!("Could not launch the app: {e}"))?;
    if !status.success() {
        return Err("Could not launch the app".into());
    }
    Ok(())
}

fn other_app_in(mime: &str, config_dirs: &[PathBuf], app_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(found) = lookup(mime, config_dirs, app_dirs) {
        return Some(found);
    }
    if mime.starts_with("text/") && mime != "text/plain" {
        return lookup("text/plain", config_dirs, app_dirs);
    }
    None
}

fn lookup(mime: &str, config_dirs: &[PathBuf], app_dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut removed = HashSet::new();
    let mut seen = HashSet::new();
    let mut terminal: Option<PathBuf> = None;

    for file in config_dirs.iter().chain(app_dirs.iter()).map(|d| d.join("mimeapps.list")) {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for id in entries_in(&text, "Default Applications", mime) {
            if let Some(path) = check_app(id, app_dirs, &removed, &mut seen, &mut terminal) {
                return Some(path);
            }
        }
        for id in entries_in(&text, "Added Associations", mime) {
            if let Some(path) = check_app(id, app_dirs, &removed, &mut seen, &mut terminal) {
                return Some(path);
            }
        }
        // removed entries apply to lower-priority mimeapps.list files and mimeinfo.cache
        for id in entries_in(&text, "Removed Associations", mime) {
            removed.insert(id.to_string());
        }
    }

    for dir in app_dirs {
        let Ok(text) = std::fs::read_to_string(dir.join("mimeinfo.cache")) else { continue };
        for id in entries_in(&text, "MIME Cache", mime) {
            if let Some(path) = check_app(id, app_dirs, &removed, &mut seen, &mut terminal) {
                return Some(path);
            }
        }
    }

    terminal
}

fn check_app(
    id: &str,
    app_dirs: &[PathBuf],
    removed: &HashSet<String>,
    seen: &mut HashSet<String>,
    terminal: &mut Option<PathBuf>,
) -> Option<PathBuf> {
    if id == VIEWER_DESKTOP || removed.contains(id) || !seen.insert(id.to_string()) {
        return None;
    }
    let path = find_desktop(id, app_dirs)?;
    let info = read_desktop(&path)?;
    if info.hidden || info.is_viewer {
        return None;
    }
    if info.terminal {
        terminal.get_or_insert(path);
        return None;
    }
    Some(path)
}

fn entries_in<'a>(text: &'a str, wanted: &str, mime: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut section = "";
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if section != wanted {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() == mime {
            out.extend(value.split(';').map(str::trim).filter(|s| !s.is_empty()));
        }
    }
    out
}

fn find_desktop(id: &str, app_dirs: &[PathBuf]) -> Option<PathBuf> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id == "." || id == ".." {
        return None;
    }
    for dir in app_dirs {
        let direct = dir.join(id);
        if direct.is_file() {
            return Some(direct);
        }
        if let Some(found) = find_dashed(dir, id) {
            return Some(found);
        }
    }
    None
}

/// Desktop IDs encode sub-folders with `-`; check only folders that actually exist.
fn find_dashed(dir: &Path, rest: &str) -> Option<PathBuf> {
    for (i, ch) in rest.char_indices() {
        if i == 0 || ch != '-' {
            continue;
        }
        let sub = dir.join(&rest[..i]);
        if !sub.is_dir() {
            continue;
        }
        let tail = &rest[i + 1..];
        let file = sub.join(tail);
        if file.is_file() {
            return Some(file);
        }
        if let Some(found) = find_dashed(&sub, tail) {
            return Some(found);
        }
    }
    None
}

struct Desktop {
    hidden: bool,
    terminal: bool,
    is_viewer: bool,
}

fn read_desktop(path: &Path) -> Option<Desktop> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut info = Desktop { hidden: false, terminal: false, is_viewer: false };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            in_entry = section.trim() == "Desktop Entry";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "Hidden" => info.hidden = value.eq_ignore_ascii_case("true"),
            "Terminal" => info.terminal = value.eq_ignore_ascii_case("true"),
            "Exec" => info.is_viewer = exec_is_viewer(value),
            _ => {}
        }
    }
    Some(info)
}

fn exec_is_viewer(exec: &str) -> bool {
    let words = split_words(exec);
    let mut iter = words.iter().map(String::as_str);
    let Some(mut cmd) = iter.next() else { return false };
    if Path::new(cmd).file_name() == Some(OsStr::new("env")) {
        let Some(next) = iter.find(|w| !w.starts_with('-') && !w.contains('=')) else { return false };
        cmd = next;
    }
    Path::new(cmd).file_name() == Some(OsStr::new(VIEWER_BIN))
}

fn split_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in s.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        match (quote, ch) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"'), '\\') | (None, '\\') => escape = true,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => quote = Some(ch),
            (None, c) if c.is_ascii_whitespace() => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn split_env_dirs(name: &str, fallback: &[&str]) -> Vec<PathBuf> {
    match std::env::var_os(name).filter(|v| !v.is_empty()) {
        Some(val) => std::env::split_paths(&val).filter(|p| !p.as_os_str().is_empty()).collect(),
        None => fallback.iter().map(PathBuf::from).collect(),
    }
}

fn config_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::config_dir() {
        dirs.push(home);
    }
    dirs.extend(split_env_dirs("XDG_CONFIG_DIRS", &["/etc/xdg"]));
    dirs
}

fn app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::data_dir() {
        dirs.push(home.join("applications"));
    }
    dirs.extend(
        split_env_dirs("XDG_DATA_DIRS", &["/usr/local/share", "/usr/share"])
            .into_iter()
            .map(|d| d.join("applications")),
    );
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
    }

    fn desktop(name: &str, exec: &str, extra: &str) -> String {
        format!("[Desktop Entry]\nName={name}\nExec={exec}\n{extra}\n")
    }

    #[test]
    fn skips_viewer_missing_and_hidden_and_prefers_gui() {
        let tmp = TempDir::new().unwrap();
        let cfg = tmp.path().join("cfg");
        let user_apps = tmp.path().join("user_apps");
        let sys_apps = tmp.path().join("sys_apps");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&user_apps).unwrap();
        fs::create_dir_all(&sys_apps).unwrap();

        write(&sys_apps.join("org.toren.viewer.desktop"), &desktop("Toren Viewer", "toren-viewer %F", ""));
        write(&sys_apps.join("alias.desktop"), &desktop("Viewer Alias", "env FOO=1 /usr/bin/toren-viewer %f", ""));
        write(&sys_apps.join("hidden.desktop"), &desktop("Hidden", "hidden-app %f", ""));
        write(&user_apps.join("hidden.desktop"), &desktop("Hidden", "hidden-app %f", "Hidden=true"));
        write(&sys_apps.join("term.desktop"), &desktop("Term", "less %f", "Terminal=true"));
        write(&sys_apps.join("gui.desktop"), &desktop("GUI", "gedit %F", "Terminal=false"));
        write(
            &cfg.join("mimeapps.list"),
            "[Default Applications]\ntext/plain=org.toren.viewer.desktop;alias.desktop;missing.desktop;hidden.desktop;term.desktop;\n[Added Associations]\ntext/plain=gui.desktop;\n",
        );

        let found = other_app_in("text/plain", &[cfg], &[user_apps, sys_apps.clone()]);
        assert_eq!(found, Some(sys_apps.join("gui.desktop")));
    }

    #[test]
    fn falls_back_to_terminal_when_no_gui_app_exists() {
        let tmp = TempDir::new().unwrap();
        let apps = tmp.path().join("apps");
        write(&apps.join("term.desktop"), &desktop("Term", "vim %f", "Terminal=true"));
        write(&apps.join("mimeinfo.cache"), "[MIME Cache]\ntext/plain=term.desktop;\n");

        let found = other_app_in("text/plain", &[], std::slice::from_ref(&apps));
        assert_eq!(found, Some(apps.join("term.desktop")));
    }

    #[test]
    fn respects_order_and_removed_associations() {
        let tmp = TempDir::new().unwrap();
        let cfg_home = tmp.path().join("cfg_home");
        let cfg_sys = tmp.path().join("cfg_sys");
        let data_home = tmp.path().join("data_home");
        let data_sys = tmp.path().join("data_sys");
        write(&data_sys.join("first.desktop"), &desktop("First", "first %f", ""));
        write(&data_sys.join("second.desktop"), &desktop("Second", "second %f", ""));
        write(&data_sys.join("third.desktop"), &desktop("Third", "third %f", ""));
        write(&data_sys.join("fourth.desktop"), &desktop("Fourth", "fourth %f", ""));

        write(&cfg_home.join("mimeapps.list"), "[Removed Associations]\nimage/png=first.desktop;second.desktop;\n");
        write(&cfg_sys.join("mimeapps.list"), "[Default Applications]\nimage/png=first.desktop;\n");
        write(&data_home.join("mimeapps.list"), "[Added Associations]\nimage/png=second.desktop;third.desktop;\n");
        write(&data_sys.join("mimeinfo.cache"), "[MIME Cache]\nimage/png=fourth.desktop;\n");

        let found = other_app_in("image/png", &[cfg_home, cfg_sys], &[data_home, data_sys.clone()]);
        assert_eq!(found, Some(data_sys.join("third.desktop")));
    }

    #[test]
    fn finds_dashed_desktop_ids_in_subfolders_and_falls_back_for_text() {
        let tmp = TempDir::new().unwrap();
        let apps = tmp.path().join("apps");
        write(&apps.join("kde/my-editor.desktop"), &desktop("My Editor", "my-editor %f", ""));
        write(&apps.join("mimeinfo.cache"), "[MIME Cache]\ntext/plain=kde-my-editor.desktop;\n");

        let found = other_app_in("text/x-rust", &[], std::slice::from_ref(&apps));
        assert_eq!(found, Some(apps.join("kde/my-editor.desktop")));
    }

    #[test]
    fn detects_only_viewer_executable() {
        assert!(exec_is_viewer("toren-viewer %F"));
        assert!(exec_is_viewer("\"/usr/local/bin/toren-viewer\" %f"));
        assert!(exec_is_viewer("env QT_QPA_PLATFORM=wayland toren-viewer %u"));
        assert!(!exec_is_viewer("toren-viewer-helper %f"));
        assert!(!exec_is_viewer("editor /tmp/toren-viewer"));
    }

    #[test]
    fn returns_none_when_only_viewer_or_nothing_matches() {
        let tmp = TempDir::new().unwrap();
        let apps = tmp.path().join("apps");
        write(&apps.join("org.toren.viewer.desktop"), &desktop("Toren Viewer", "toren-viewer %F", ""));
        write(&apps.join("mimeinfo.cache"), "[MIME Cache]\napplication/pdf=org.toren.viewer.desktop;\n");

        assert_eq!(other_app_in("application/pdf", &[], &[apps]), None);
    }
}
