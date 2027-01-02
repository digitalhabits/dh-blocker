use serde::Serialize;
use tauri_plugin_dialog::DialogExt;

#[derive(Debug, Clone, Serialize)]
pub struct InstalledApp {
    /// Human-readable name (e.g. "Google Chrome", "Mozilla Firefox")
    pub display_name: String,
    /// Process name the app_watcher should match against (e.g. "chrome", "firefox")
    pub process_name: String,
    /// Where it is installed, shown so that similar apps can be told apart
    pub path: String,
    /// What the app calls itself inside its file (Windows only). Empty when it
    /// does not say, and left out when the file could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_name: Option<String>,
}

/// An app chosen in the file dialog.
#[derive(Debug, Clone, Serialize)]
pub struct PickedApp {
    pub name: String,
    /// As in `InstalledApp`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_name: Option<String>,
}

/// What the app at `path` calls itself, saved with it so that it is known
/// after a rename, and no other app passes as it by taking its file name.
fn own_name_of(_path: &std::path::Path) -> Option<String> {
    #[cfg(target_os = "windows")]
    return crate::app_watcher::own_name_to_save(_path);
    #[cfg(not(target_os = "windows"))]
    None
}

/// Open a file picker dialog to select one or more applications.
///
/// This is the only command exported from this module — the
/// previous get_running_apps + minimize_app helpers were dead code
/// (registered with Tauri but never invoked from the frontend) AND
/// they shelled out to osascript / PowerShell with arguments that
/// touched System Events on macOS and triggered the Automation TCC
/// permission dialog. Removing them lets the app start with one
/// fewer system-permission prompt at first launch. Real running-
/// process introspection lives in app_watcher (sysinfo-based) and
/// in the enforcer's quit_browser path.
#[tauri::command]
pub async fn open_app_picker(app: tauri::AppHandle) -> Result<Vec<PickedApp>, String> {
    #[cfg(target_os = "macos")]
    let default_path = std::path::Path::new("/Applications");

    #[cfg(target_os = "windows")]
    let default_path = std::path::Path::new("C:\\Program Files");

    #[cfg(target_os = "linux")]
    let default_path = std::path::Path::new("/usr/share/applications");

    let files = app
        .dialog()
        .file()
        .set_title("Choose apps")
        .set_directory(default_path)
        .blocking_pick_files();

    match files {
        Some(file_paths) => {
            let mut apps = Vec::new();
            for file_path in file_paths {
                if let Ok(path) = file_path.into_path() {
                    apps.push(PickedApp {
                        name: picked_app_name(&path),
                        own_name: own_name_of(&path),
                    });
                }
            }
            Ok(apps)
        }
        None => Ok(Vec::new()),
    }
}

/// The name to save for an app chosen in the file dialog: what it is called
/// there. On macOS only if the app calls itself that too, since allow mode does
/// not trust other file names. Visual Studio Code.app calls itself "Code".
/// Windows saves that beside the file name instead (`own_name_of`).
fn picked_app_name(path: &std::path::Path) -> String {
    let name = path.file_stem().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy().into_owned();
    #[cfg(target_os = "macos")]
    if crate::app_watcher::own_app_names(path)
        .is_some_and(|own| !crate::app_watcher::is_own_app_name(&name, &own))
    {
        return macos_bundle_executable(path).unwrap_or(name);
    }
    name
}

/// Return a list of installed applications for the in-app picker.
///
/// On Windows: scans Start Menu shortcuts (.lnk) from both the
/// system-wide and per-user locations, resolves each to its target
/// executable, and returns `{ display_name, process_name }` pairs.
///
/// On macOS: scans /Applications and /System/Applications for .app bundles.
#[tauri::command]
pub async fn list_installed_apps() -> Result<Vec<InstalledApp>, String> {
    #[cfg(target_os = "windows")]
    {
        list_installed_apps_windows()
    }

    #[cfg(target_os = "macos")]
    {
        list_installed_apps_macos()
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
}

// ---- Windows implementation ------------------------------------------------

#[cfg(target_os = "windows")]
fn list_installed_apps_windows() -> Result<Vec<InstalledApp>, String> {
    use std::collections::{HashMap, HashSet};
    use std::ffi::OsStr;
    use std::path::PathBuf;

    // Collect .lnk files from both Start Menu locations
    let mut lnk_paths: Vec<PathBuf> = Vec::new();

    // System-wide Start Menu
    if let Ok(programdata) = std::env::var("ProgramData") {
        let system_start =
            PathBuf::from(programdata).join("Microsoft\\Windows\\Start Menu\\Programs");
        collect_lnk_files(&system_start, &mut lnk_paths);
    }

    // Per-user Start Menu
    if let Ok(appdata) = std::env::var("APPDATA") {
        let user_start = PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs");
        collect_lnk_files(&user_start, &mut lnk_paths);
    }

    // Resolve each .lnk to its target exe
    let mut apps: Vec<InstalledApp> = Vec::new();
    let mut seen_process_names: HashSet<String> = HashSet::new();
    // Track display names to handle duplicates
    let mut display_name_to_process: HashMap<String, String> = HashMap::new();

    for lnk_path in &lnk_paths {
        let display_name = lnk_path
            .file_stem()
            .unwrap_or(OsStr::new(""))
            .to_string_lossy()
            .to_string();

        if display_name.is_empty() || should_filter_out(&display_name) {
            continue;
        }

        // Try to resolve the .lnk target
        let (process_name, path) = match resolve_lnk_target(lnk_path) {
            Some(target_path) => {
                let target = std::path::Path::new(&target_path);
                // Only include .exe targets
                match target.extension().and_then(|e| e.to_str()) {
                    Some(ext) if ext.eq_ignore_ascii_case("exe") => {
                        (picked_app_name(target), target_path)
                    }
                    _ => continue, // Skip non-exe shortcuts (e.g., URLs, folders)
                }
            }
            None => {
                // Can't resolve — skip this shortcut
                continue;
            }
        };

        if process_name.is_empty() || should_filter_process(&process_name) {
            continue;
        }

        // Deduplicate by process name (keep first display name seen)
        let proc_lower = process_name.to_lowercase();
        if seen_process_names.contains(&proc_lower) {
            continue;
        }
        seen_process_names.insert(proc_lower.clone());
        display_name_to_process.insert(display_name.clone(), process_name.clone());

        apps.push(InstalledApp {
            display_name,
            process_name,
            own_name: own_name_of(std::path::Path::new(&path)),
            path,
        });
    }

    // Sort alphabetically by display name
    apps.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });

    Ok(apps)
}

#[cfg(target_os = "windows")]
fn collect_lnk_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_lnk_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("lnk") {
                out.push(path);
            }
        }
    }
}

/// Resolve a .lnk shortcut to its target path using COM IShellLinkW.
#[cfg(target_os = "windows")]
fn resolve_lnk_target(lnk_path: &std::path::Path) -> Option<String> {
    use windows::core::GUID;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM,
    };
    use windows::Win32::UI::Shell::IShellLinkW;

    // COM needs to be initialized on this thread
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let result = unsafe {
        // CLSID_ShellLink = {00021401-0000-0000-C000-000000000046}
        let clsid_shell_link = GUID::from_values(
            0x00021401,
            0x0000,
            0x0000,
            [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
        );

        let shell_link: IShellLinkW =
            CoCreateInstance(&clsid_shell_link, None, CLSCTX_INPROC_SERVER).ok()?;

        let persist_file: IPersistFile = windows::core::Interface::cast(&shell_link).ok()?;

        let wide_path = HSTRING::from(lnk_path.as_os_str());
        persist_file.Load(&wide_path, STGM(0)).ok()?;

        let mut target_buf = [0u16; 260]; // MAX_PATH
        let mut find_data = WIN32_FIND_DATAW::default();
        shell_link
            .GetPath(&mut target_buf, &mut find_data, 0)
            .ok()?;

        let len = target_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(target_buf.len());
        let target = String::from_utf16_lossy(&target_buf[..len]);

        if target.is_empty() {
            None
        } else {
            Some(target)
        }
    };

    unsafe {
        CoUninitialize();
    }
    result
}

/// Filter out system utilities and internal tools that users shouldn't block.
#[cfg(target_os = "windows")]
fn should_filter_out(display_name: &str) -> bool {
    let lower = display_name.to_lowercase();
    let filtered = [
        "uninstall",
        "setup",
        "installer",
        "update",
        "updater",
        "repair",
        "remove",
        "readme",
        "license",
        "help",
        "component services",
        "computer management",
        "event viewer",
        "performance monitor",
        "registry editor",
        "disk cleanup",
        "task manager",
        "resource monitor",
        "system configuration",
        "print management",
        "odbc data",
        "character map",
        "steps recorder",
        "recovery",
        "windows memory",
        "system information",
        "windows fax",
        "iscsicpl",
        "dfrgui",
        "magnify",
        "narrator",
        "on-screen keyboard",
        "voice access",
        "accessibility",
        "administrative tools",
        // Internal / dev tools
        "visual studio installer",
        "developer command",
        "x86_64",
        "x64",
        "arm64",
    ];
    filtered.iter().any(|f| lower.contains(f))
}

/// Filter out system processes that should never be blocked.
#[cfg(target_os = "windows")]
fn should_filter_process(process_name: &str) -> bool {
    let lower = process_name.to_lowercase();
    let filtered = [
        "explorer",
        "cmd",
        "powershell",
        "pwsh",
        "conhost",
        "redd-block",
        "reddblock",
        "setup",
        "uninstall",
        "update",
        "msiexec",
        "mmc",
        "dxdiag",
        "regedit",
        "taskmgr",
        "control",
        "systeminfo",
        "msconfig",
        "winver",
    ];
    filtered.iter().any(|f| lower == *f)
}

// ---- macOS implementation --------------------------------------------------

#[cfg(target_os = "macos")]
fn list_installed_apps_macos() -> Result<Vec<InstalledApp>, String> {
    use std::collections::HashSet;

    let mut apps: Vec<InstalledApp> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Apple keeps its own apps, such as Notes and Mail, in the second folder.
    for path in ["/Applications", "/System/Applications"]
        .iter()
        .flat_map(|folder| macos_app_bundles(folder.as_ref()))
    {
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if should_filter_macos(name) || !seen.insert(name.to_lowercase()) {
            continue;
        }
        apps.push(InstalledApp {
            display_name: macos_display_name(&path).unwrap_or_else(|| name.to_string()),
            process_name: macos_bundle_executable(&path).unwrap_or_else(|| name.to_string()),
            own_name: None,
            path: path.to_string_lossy().into_owned(),
        });
    }

    apps.sort_by(|a, b| {
        a.display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase())
    });
    Ok(apps)
}

/// The apps in `folder` and in the folders directly inside it, which is where
/// Utilities and some large suites keep theirs.
#[cfg(target_os = "macos")]
fn macos_app_bundles(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let is_app = |path: &std::path::PathBuf| path.extension().is_some_and(|ext| ext == "app");
    let entries = |folder: &std::path::Path| {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    let (mut apps, others): (Vec<_>, Vec<_>) = entries(folder).into_iter().partition(is_app);
    apps.extend(others.iter().flat_map(|sub| entries(sub)).filter(is_app));
    apps
}

/// The name Finder shows, in the user's language: "Noter" for Notes.app on a
/// Danish Mac.
#[cfg(target_os = "macos")]
fn macos_display_name(app_path: &std::path::Path) -> Option<String> {
    use objc2_foundation::{NSFileManager, NSString};

    let path = NSString::from_str(app_path.to_str()?);
    let name = NSFileManager::defaultManager()
        .displayNameAtPath(&path)
        .to_string();
    // Finder keeps the ending for people who chose to see file extensions.
    let name = name.strip_suffix(".app").unwrap_or(&name);
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(target_os = "macos")]
fn macos_bundle_executable(app_path: &std::path::Path) -> Option<String> {
    let plist_path = app_path.join("Contents/Info.plist");
    let value = plist::Value::from_file(&plist_path).ok()?;
    let dict = value.as_dictionary()?;
    dict.get("CFBundleExecutable")
        .and_then(|v| v.as_string())
        .map(|s| s.to_string())
}

#[cfg(target_os = "macos")]
fn should_filter_macos(name: &str) -> bool {
    let lower = name.to_lowercase();
    let filtered = [
        "uninstall",
        "installer",
        "migration assistant",
        "directory utility",
        "disk utility",
        "system preferences",
        "system settings",
        "system information",
    ];
    filtered.iter().any(|f| lower.contains(f))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_macos_list_includes_apples_own_apps() {
        let listed: Vec<String> = list_installed_apps_macos()
            .unwrap()
            .into_iter()
            .map(|app| app.process_name)
            .collect();
        for name in ["Safari", "Notes", "Calendar", "Terminal"] {
            assert!(listed.iter().any(|app| app == name), "{name} is missing");
        }
        // Where Blocker's access to other apps can be switched off.
        assert!(!listed.iter().any(|app| app == "System Settings"));
    }

    #[test]
    fn a_picked_app_is_saved_by_a_name_it_calls_itself() {
        let folder = std::env::temp_dir().join(format!("redd-picked-{}", std::process::id()));
        let picked = |file_name: &str, own_name: &str, executable: &str| {
            let app = folder.join(format!("{file_name}.app"));
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            let mut info = plist::Dictionary::new();
            info.insert("CFBundleName".into(), own_name.into());
            info.insert("CFBundleExecutable".into(), executable.into());
            plist::Value::Dictionary(info)
                .to_file_xml(app.join("Contents/Info.plist"))
                .unwrap();
            picked_app_name(&app)
        };
        let code = picked("Visual Studio Code", "Code", "Code");
        // Chrome's web apps all share one executable name.
        let web_app = picked("Facebook", "Facebook", "app_mode_loader");
        let unreadable = picked_app_name(&folder.join("Unknown.app"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(code, "Code");
        assert_eq!(web_app, "Facebook");
        assert_eq!(unreadable, "Unknown");
    }
}

#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::*;

    #[test]
    fn a_picked_exe_keeps_its_file_name_beside_what_it_calls_itself() {
        let folder = std::env::temp_dir().join(format!("redd-picked-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let charmap = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\charmap.exe");
        let picked = |file_name: &str| {
            let exe = folder.join(file_name);
            std::fs::copy(&charmap, &exe).unwrap();
            (picked_app_name(&exe), own_name_of(&exe))
        };
        let renamed = picked("work.exe");
        let nameless = folder.join("plain.exe");
        std::fs::write(&nameless, "no version info").unwrap();
        let nameless = own_name_of(&nameless);
        let unreadable = own_name_of(&folder.join("Unknown.exe"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(renamed.0, "work");
        assert_eq!(renamed.1.unwrap().to_lowercase(), "charmap");
        assert_eq!(nameless.as_deref(), Some(""));
        assert_eq!(unreadable, None);
    }
}
