//! What a Windows program calls itself in its version info, which renaming
//! its .exe does not change (#365).
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::SystemTime;

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

/// Names that many unrelated programs carry, because they were built with the
/// same tool. They say nothing about which app it is.
const SHARED_NAMES: &[&str] = &[
    "app",
    "bun",
    "deno",
    "dummy",
    "electron",
    "install",
    "installer",
    "java",
    "javaw",
    "launcher",
    "main",
    "node",
    "nw",
    "nwjs",
    "program",
    "python",
    "pythonw",
    "setup",
    "squirrel",
    "stub",
    "uninstall",
    "update",
    "updater",
];

#[derive(Clone, Default)]
struct VersionInfo {
    own_name: Option<String>,
    /// The product name and description, which are for people to read.
    titles: [String; 2],
    from_microsoft: bool,
}

impl VersionInfo {
    fn has_title_of(&self, exe: &Path) -> bool {
        let file_name = exe.file_stem().and_then(std::ffi::OsStr::to_str);
        file_name.is_some_and(|name| self.titles.iter().any(|t| is_same_app_name(name, t)))
    }
}

/// The name of the program in `exe` according to itself, without ".exe".
/// `None` when it does not clearly say one.
pub(super) fn own_name(exe: &Path) -> Option<String> {
    // Only Windows itself can rename these, and some have odd names inside.
    if is_in_windows_folder(exe) {
        return None;
    }
    version_info(exe)?.own_name
}

/// `own_name`, also for the programs of Windows itself. Empty when there is
/// none, and `None` when the file cannot be read.
pub(super) fn name_inside(exe: &Path) -> Option<String> {
    Some(version_info(exe)?.own_name.unwrap_or_default())
}

/// What the picked apps called themselves then, by the name they are saved
/// under, in lower case.
static SAVED_NAMES: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

pub(super) fn set_saved_names(names: impl IntoIterator<Item = (String, String)>) {
    let names = names.into_iter();
    let names = names.map(|(app, name)| (app.to_lowercase(), name));
    if let Ok(mut saved) = SAVED_NAMES.write() {
        *saved = Some(names.collect());
    }
}

pub(super) fn saved_name(app: &str) -> Option<String> {
    let saved = SAVED_NAMES.read().ok()?;
    saved.as_ref()?.get(&app.to_lowercase()).cloned()
}

/// Whether `exe` has nothing inside that tells which app it is, not even a
/// title that fits its file name.
///
/// Failure direction: a file we cannot read, or that Windows keeps in its own
/// folders, does not count as saying nothing, so it is let through.
pub(super) fn says_nothing(exe: &Path) -> bool {
    if is_in_windows_folder(exe) {
        return false;
    }
    version_info(exe).is_some_and(|info| info.own_name.is_none() && !info.has_title_of(exe))
}

/// Whether `exe` clearly calls itself something other than its file name, as
/// it does after a rename. Any of its names may explain the file name.
///
/// Failure direction: when in doubt the file name counts, so that an app
/// someone allowed is never hidden over missing or unusual version info. A
/// renamed app that does not say what it is therefore still gets through.
pub(super) fn is_renamed(exe: &Path) -> bool {
    let file_name = exe.file_stem().and_then(std::ffi::OsStr::to_str);
    let (Some(file_name), Some(own_name)) = (file_name, own_name(exe)) else {
        return false;
    };
    !is_same_app_name(file_name, &own_name)
        && !version_info(exe).is_some_and(|info| info.has_title_of(exe))
}

pub(super) fn is_from_microsoft(exe: &Path) -> bool {
    version_info(exe).is_some_and(|info| info.from_microsoft)
}

/// Whether `exe` is where Windows keeps its own programs. Putting a file there
/// takes an administrator.
pub(super) fn is_in_windows_folder(exe: &Path) -> bool {
    super::windows_system_root().is_some_and(|root| {
        ["", "System32", "SysWOW64"]
            .iter()
            .any(|folder| super::windows_parent_is(exe.parent(), &root.join(folder)))
    })
}

/// "git" and "git-bash", or "pycharm64" and "PyCharm".
fn is_same_app_name(a: &str, b: &str) -> bool {
    let plain = |name: &str| -> String {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let (a, b) = (plain(a), plain(b));
    a == b || (a.len().min(b.len()) >= 3 && (a.contains(&b) || b.contains(&a)))
}

/// Kept per file, as the watcher asks about every process on every sweep. A
/// file that is renamed or replaced has another path, time or size.
///
/// A program can be renamed while it runs, and we may still have its old path.
/// With no file there any more, what we read earlier is still about it.
///
/// `None` when the file cannot be read now.
fn version_info(exe: &Path) -> Option<VersionInfo> {
    type Stamp = (SystemTime, SystemTime, u64);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Stamp, VersionInfo)>>> = OnceLock::new();

    let stamp =
        std::fs::metadata(exe).and_then(|file| Ok((file.modified()?, file.created()?, file.len())));
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(known) = cache.lock() {
        let still_true = |seen: &Stamp| match &stamp {
            Ok(stamp) => stamp == seen,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        if let Some((_, info)) = known.get(exe).filter(|(seen, _)| still_true(seen)) {
            return Some(info.clone());
        }
    }
    let stamp = stamp.ok()?;
    // Not kept when the file is in use, so that it is tried again.
    let info = read_version_info(exe)?;
    if let Ok(mut known) = cache.lock() {
        known.insert(exe.to_path_buf(), (stamp, info.clone()));
    }
    Some(info)
}

/// `None` when the file could not be opened now. A file without version info
/// gives an empty answer.
fn read_version_info(exe: &Path) -> Option<VersionInfo> {
    let path = HSTRING::from(exe);
    let mut data;
    // SAFETY: `data` has the size Windows asked for and outlives the call.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        data = vec![0u8; size as usize];
        let read = match size {
            0 => Err(windows::core::Error::from_thread()),
            _ => GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()),
        };
        if let Err(e) = read {
            let in_use = [ERROR_SHARING_VIOLATION, ERROR_ACCESS_DENIED];
            return (!in_use.iter().any(|code| code.to_hresult() == e.code()))
                .then(VersionInfo::default);
        }
    }
    let original = text(&data, "OriginalFilename");
    let internal = text(&data, "InternalName");
    Some(VersionInfo {
        own_name: pick_own_name(&original, &internal),
        titles: [text(&data, "ProductName"), text(&data, "FileDescription")],
        from_microsoft: text(&data, "CompanyName").starts_with("Microsoft"),
    })
}

/// Which of the two names to go by. Electron apps often leave the first empty
/// or as "electron.exe", with the app's name in the second.
fn pick_own_name(original: &str, internal: &str) -> Option<String> {
    let clean = |name: &str| {
        let name = name.trim_matches(|c: char| c.is_whitespace() || c == '"');
        // Windows adds ".mui" when the texts come from a language file.
        let end = name.len().saturating_sub(4);
        match name.get(end..) {
            Some(tail) if tail.eq_ignore_ascii_case(".mui") => name[..end].trim_end().to_string(),
            _ => name.to_string(),
        }
    };
    let (original, internal) = (clean(original), clean(internal));
    let usable = |name: &str| {
        let stem = super::strip_exe_suffix(name);
        let shared = SHARED_NAMES.iter().any(|s| stem.eq_ignore_ascii_case(s));
        // "*.exe", and libraries such as "msinfo.dll", name no program.
        let odd = stem.is_empty() || stem.contains(['*', '.']);
        (!shared && !odd).then(|| stem.to_string())
    };
    let is_exe = super::strip_exe_suffix(&original) != original;
    if !original.is_empty() && !is_exe {
        return None;
    }
    usable(&original).or_else(|| usable(&internal))
}

/// One text from the version info, in the first language it has.
fn text(data: &[u8], key: &str) -> String {
    let query = |path: &HSTRING| -> Option<(*const u16, usize)> {
        let (mut value, mut len) = (std::ptr::null_mut(), 0u32);
        // SAFETY: `data` was filled by GetFileVersionInfoW.
        let found = unsafe { VerQueryValueW(data.as_ptr().cast(), path, &mut value, &mut len) };
        (found.as_bool() && !value.is_null() && len > 0).then_some((value.cast(), len as usize))
    };
    // SAFETY: the pointers are into `data`, for the length Windows gave.
    unsafe {
        let Some((languages, bytes)) = query(&HSTRING::from_wide(
            w!(r"\VarFileInfo\Translation").as_wide(),
        )) else {
            return String::new();
        };
        if bytes < 4 {
            return String::new();
        }
        let (language, codepage) = (*languages, *languages.add(1));
        let path = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{key}");
        let Some((value, len)) = query(&HSTRING::from(path)) else {
            return String::new();
        };
        let value = String::from_utf16_lossy(std::slice::from_raw_parts(value, len));
        value.split('\0').next().unwrap_or_default().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_names_are_taken_only_when_they_say_which_app_it_is() {
        for (original, internal, expected) in [
            ("Discord.exe", "Discord", Some("Discord")),
            ("NOTEPAD.EXE.MUI", "Notepad", Some("NOTEPAD")),
            ("WEXTRACT.EXE            .MUI", "", Some("WEXTRACT")),
            // Electron apps.
            ("", "Notion", Some("Notion")),
            ("electron.exe", "Slack", Some("Slack")),
            ("electron.exe", "Electron", None),
            ("setup.exe", "", None),
            ("", "bun", None),
            ("", "", None),
            ("*.exe", "", None),
            ("msinfo.dll.mui", "msinfo.dll", None),
            (".NET Host", ".NET Host", None),
        ] {
            assert_eq!(
                pick_own_name(original, internal).as_deref(),
                expected,
                "{original:?} {internal:?}"
            );
        }
    }

    #[test]
    fn names_of_one_app_may_be_longer_or_shorter() {
        assert!(is_same_app_name("git-bash", "git"));
        assert!(is_same_app_name("MuseScore4", "MuseScore"));
        assert!(!is_same_app_name("notepad", "Notion"));
        assert!(!is_same_app_name("go", "Godot"));
    }
}
