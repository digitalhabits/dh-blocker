use super::*;

#[cfg(target_os = "windows")]
#[test]
fn saved_outlook_rules_cover_new_and_classic_windows_clients() {
    let saved = ["Microsoft Outlook".to_owned(), "OUTLOOK".to_owned()];
    for exe in ["olk.exe", "OUTLOOK.EXE"] {
        assert_eq!(
            current_entry_origin(&saved, &[], false, exe, None),
            Some(EntryOrigin::Blocklist)
        );
        assert!(process_is_allowed(&saved[..1], exe, None));
    }
    assert!(!process_matches_blocked(&saved[0], "olk-helper.exe", None));
    assert!(!process_is_allowed(&saved[1..], "olk.exe", None));
    assert!(!process_matches_blocked("olk", "OUTLOOK.EXE", None));
}

// The watcher's two dangerous behaviours are "acts on the wrong process"
// and "acts on the right process too early". Both are
// decided by pure functions — the protection list, the label matcher,
// and the phase machine — so they are asserted here directly.
//
// Not covered at this layer: `sweep` itself, which needs a live
// `sysinfo::Process` to enrol a PID, except for one macOS test that a
// blocked app is never quit.

// ---- protection list --------------------------------------------

#[test]
fn protected_names_are_never_targets() {
    // Quitting any of these would either kill the blocker itself —
    // the one process that must survive to keep enforcing — or take
    // the desktop down with it.
    for name in [
        "Digital Habits Blocker",
        "Digital Habits: Blocker",
        "ReDD Blocker",
        "redd-block",
        "Finder",
        "loginwindow",
        "WindowServer",
        "explorer.exe",
        "dwm.exe",
        "winlogon.exe",
    ] {
        assert!(is_protected_app_name(name), "{name} must be protected");
    }
}

#[test]
fn protection_ignores_case_and_the_exe_suffix() {
    assert!(is_protected_app_name("finder"));
    assert!(is_protected_app_name("FINDER"));
    assert!(is_protected_app_name("EXPLORER.EXE"));
    // "Taskmgr" is listed without a suffix; the Windows process carries one.
    assert!(is_protected_app_name("Taskmgr.exe"));
    assert!(is_protected_app_name("Task Manager"));
}

#[test]
fn ordinary_apps_are_not_protected() {
    // An over-broad protection rule silently exempts apps the user
    // asked to block, which reads as "blocking is broken".
    for name in [
        "Safari",
        "Slack",
        "Microsoft Word",
        "Finder Helper",
        "MyWindowServerThing",
        "chrome.exe",
    ] {
        assert!(!is_protected_app_name(name), "{name} must not be protected");
    }
}

// ---- label matching ---------------------------------------------

#[test]
fn label_matches_process_name_case_insensitively() {
    assert!(process_matches_app_label("Slack", "Slack", None));
    assert!(process_matches_app_label("slack", "Slack", None));
    assert!(process_matches_app_label("Chrome", "chrome.exe", None));
}

#[test]
fn label_matches_a_name_carrying_an_invisible_direction_mark() {
    // macOS reports WhatsApp's process name with a leading U+200E. Left in, it
    // never equals the label the user picked: in allow mode that quits an app
    // they explicitly allowed, and in block mode it quietly blocks nothing.
    assert!(process_matches_app_label(
        "WhatsApp",
        "\u{200E}WhatsApp",
        None
    ));
    assert!(is_protected_app_name("\u{200E}Finder"));
}

#[test]
fn label_does_not_match_a_different_app_with_a_shared_prefix() {
    // Substring matching here would quit apps the user never listed.
    assert!(!process_matches_app_label("Slack", "Slackbot", None));
    assert!(!process_matches_app_label("Code", "Codex", None));
    assert!(!process_matches_app_label("Mail", "Mailspring", None));
}

#[cfg(target_os = "macos")]
#[test]
fn label_matches_the_bundle_directory_when_the_executable_differs() {
    // sysinfo reports the bundle executable ("studio"), the user's list
    // holds the bundle name ("Android Studio") — without the path check
    // the app is simply never matched and never blocked.
    let exe = std::path::Path::new("/Applications/Android Studio.app/Contents/MacOS/studio");
    assert!(process_matches_app_label(
        "Android Studio",
        "studio",
        Some(exe)
    ));
    assert!(!process_matches_app_label("Xcode", "studio", Some(exe)));
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_path_match_does_not_fire_on_a_longer_bundle_name() {
    let exe = std::path::Path::new("/Applications/Codex.app/Contents/MacOS/Codex");
    assert!(!process_matches_app_label("Code", "Codex", Some(exe)));
}

/// A folder that is removed again when the test ends.
#[cfg(any(target_os = "macos", target_os = "windows"))]
struct TestFolder(std::path::PathBuf);

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl TestFolder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("redd-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An `.app` on disk, called `file_name` in Finder and `own_name` inside.
/// Returns its executable.
#[cfg(target_os = "macos")]
fn app_on_disk(
    folder: &std::path::Path,
    file_name: &str,
    own_name: &str,
    executable: &str,
) -> std::path::PathBuf {
    let contents = folder.join(format!("{file_name}.app/Contents"));
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    let mut info = plist::Dictionary::new();
    info.insert("CFBundleName".into(), own_name.into());
    info.insert("CFBundleExecutable".into(), executable.into());
    plist::Value::Dictionary(info)
        .to_file_xml(contents.join("Info.plist"))
        .unwrap();
    contents.join("MacOS").join(executable)
}

#[cfg(target_os = "macos")]
#[test]
fn renaming_an_app_to_an_allowed_one_does_not_allow_it() {
    // Regression for #365.
    let folder = TestFolder::new("renamed");
    let exe = app_on_disk(&folder.0, "Notes", "Notion", "Notion");
    let allowed = ["Notes".to_string()];
    assert!(!process_is_allowed(&allowed, "Notion", Some(&exe)));
    // An app without a display name is reported by its file name.
    assert!(!process_is_allowed(&allowed, "Notes", Some(&exe)));
    // A helper inside the renamed app.
    let helper = folder
        .0
        .join("Notes.app/Contents/Frameworks/Notion Helper.app/Contents/MacOS/Notion Helper");
    assert!(!process_is_allowed(
        &allowed,
        "Notion Helper",
        Some(&helper)
    ));
    // Nor does naming it after an app that allow mode always leaves alone.
    let exe = app_on_disk(&folder.0, "Installer", "Notion", "Notion");
    assert!(!is_allow_mode_exempt("Notion", Some(&exe)));
    // A block by the name it goes by still holds.
    assert!(process_matches_blocked("Installer", "Notion", Some(&exe)));
}

#[cfg(target_os = "macos")]
#[test]
fn an_allowed_app_stays_allowed_by_any_of_its_own_names() {
    let folder = TestFolder::new("own-names");
    let allows = |label: &str, name: &str, exe: &std::path::Path| {
        process_is_allowed(&[label.to_string()], name, Some(exe))
    };
    let studio = app_on_disk(&folder.0, "Android Studio", "Android Studio", "studio");
    assert!(allows("Android Studio", "studio", &studio));
    assert!(allows("studio", "Android Studio", &studio));
    // Renamed by its owner, it is still the app they allowed.
    let renamed = app_on_disk(&folder.0, "Work", "Android Studio", "studio");
    assert!(allows("studio", "Android Studio", &renamed));
    assert!(allows("Android Studio", "Android Studio", &renamed));
    // A version after the name, and a name in the user's language.
    let versioned = app_on_disk(&folder.0, "PyCharm 2026.1", "PyCharm", "pycharm");
    assert!(allows("PyCharm 2026.1", "PyCharm", &versioned));
    let notes = app_on_disk(&folder.0, "Notes", "Notes", "Notes");
    assert!(allows("Noter", "Noter", &notes));
    // Only whole names count.
    let mail = app_on_disk(&folder.0, "Mailspring", "Mail", "Mail");
    assert!(!allows("Mailspring", "Mail", &mail));
    // Its own names cannot be read.
    let unreadable = folder.0.join("Unknown.app/Contents/MacOS/x");
    assert!(allows("Unknown", "x", &unreadable));
}

/// A copy of Character Map, which calls itself "charmap" inside, under
/// another file name.
#[cfg(target_os = "windows")]
fn renamed_charmap(folder: &TestFolder, file_name: &str) -> std::path::PathBuf {
    let exe = folder.0.join(file_name);
    std::fs::copy(in_system32("charmap.exe"), &exe).unwrap();
    exe
}

#[cfg(target_os = "windows")]
fn in_system32(file_name: &str) -> std::path::PathBuf {
    windows_system_root()
        .unwrap()
        .join("System32")
        .join(file_name)
}

/// What a space that blocks `blocked`, or one that allows only `allowed`,
/// does with a running app.
#[cfg(target_os = "windows")]
fn origin_of(blocked: &[&str], allowed: &[&str], exe: &std::path::Path) -> Option<EntryOrigin> {
    let labels = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let name = exe.file_name().unwrap().to_str().unwrap();
    current_entry_origin(
        &labels(blocked),
        &labels(allowed),
        !allowed.is_empty(),
        name,
        Some(exe),
    )
}

#[cfg(target_os = "windows")]
#[test]
fn renaming_a_blocked_exe_does_not_unblock_it() {
    // Regression for #365.
    let folder = TestFolder::new("blocked-exe");
    let exe = renamed_charmap(&folder, "harmless.exe");
    assert_eq!(
        origin_of(&["charmap"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
    // Its file name still counts as well.
    assert_eq!(
        origin_of(&["harmless"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
    assert_eq!(origin_of(&["notepad"], &[], &exe), None);
}

#[cfg(target_os = "windows")]
#[test]
fn an_allowed_app_we_know_nothing_about_goes_by_its_file_name() {
    // Typed by hand, or in a space from before #365: never hide it by mistake.
    let folder = TestFolder::new("allowed-exe");
    for (label, file_name) in [("notepad", "notepad.exe"), ("Microsoft Outlook", "olk.exe")] {
        let exe = renamed_charmap(&folder, file_name);
        assert_eq!(origin_of(&[], &[label], &exe), None, "{file_name}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn renaming_an_exe_to_one_we_never_touch_does_not_protect_it() {
    let folder = TestFolder::new("protected-exe");
    let pid = sysinfo::Pid::from_u32(0);
    for name in [
        "explorer.exe",
        "svchost.exe",
        "ApplicationFrameHost.exe",
        "Taskmgr.exe",
        "redd-block.exe",
    ] {
        let exe = renamed_charmap(&folder, name);
        assert!(!is_protected_process(name, Some(&exe), pid), "{name}");
    }
    for name in [
        "msiexec.exe",
        "wusa.exe",
        "digital-habits-blocker_3.14.0_x64-setup.exe",
    ] {
        let exe = renamed_charmap(&folder, name);
        assert!(!is_allow_mode_exempt(name, Some(&exe)), "{name}");
    }
    // Without version info, only the folder can tell it from the real one.
    let exe = folder.0.join("explorer.exe");
    std::fs::write(&exe, "no version info").unwrap();
    assert!(!is_protected_process("explorer.exe", Some(&exe), pid));
}

#[cfg(target_os = "windows")]
#[test]
fn the_real_windows_and_blocker_processes_stay_protected() {
    let folder = TestFolder::new("real-exe");
    let pid = sysinfo::Pid::from_u32(0);
    let windows = windows_system_root().unwrap();
    for exe in [
        windows.join("Explorer.EXE"),
        windows.join(r"SysWOW64\explorer.exe"),
        in_system32("svchost.exe"),
        in_system32("dwm.exe"),
        in_system32("winlogon.exe"),
        in_system32("ApplicationFrameHost.exe"),
        in_system32("Taskmgr.exe"),
    ] {
        let name = exe.file_name().unwrap().to_str().unwrap();
        assert!(is_protected_process(name, Some(&exe), pid), "{exe:?}");
        // Windows does not tell us where some of these run from.
        assert!(is_protected_process(name, None, pid), "{name}");
    }
    for name in ["msiexec.exe", "wusa.exe"] {
        assert!(is_allow_mode_exempt(name, Some(&in_system32(name))));
        assert!(is_allow_mode_exempt(name, None));
    }
    // Our own builds do not fill in an original name.
    let exe = folder.0.join("redd-block.exe");
    std::fs::write(&exe, "no version info").unwrap();
    assert!(is_protected_process("redd-block.exe", Some(&exe), pid));
}

#[cfg(target_os = "windows")]
#[test]
fn an_allowed_exe_is_not_hidden_over_an_odd_original_name() {
    let folder = TestFolder::new("odd-exe");
    // Renamed by its owner, it is still the app they allowed.
    let exe = renamed_charmap(&folder, "work.exe");
    assert_eq!(origin_of(&[], &["charmap"], &exe), None);
    // A longer or shorter form of its own name.
    let exe = renamed_charmap(&folder, "charmap-arm64.exe");
    assert_eq!(origin_of(&[], &["charmap-arm64"], &exe), None);
    // Called by the description inside, "Character Map".
    let exe = renamed_charmap(&folder, "Character Map.exe");
    assert_eq!(origin_of(&[], &["Character Map"], &exe), None);
    // No version info, and no file to read.
    let exe = folder.0.join("notepad.exe");
    std::fs::write(&exe, "no version info").unwrap();
    assert_eq!(origin_of(&[], &["notepad"], &exe), None);
    std::fs::remove_file(&exe).unwrap();
    assert_eq!(origin_of(&[], &["notepad"], &exe), None);
    // Part of Windows: System Information calls itself "msinfo.dll".
    assert_eq!(
        origin_of(&[], &["msinfo32"], &in_system32("msinfo32.exe")),
        None
    );
}

#[cfg(target_os = "windows")]
#[test]
fn another_app_cannot_pass_as_a_picked_one_by_its_file_name() {
    // No other test uses these labels: what is saved is shared by all tests.
    let folder = TestFolder::new("nameless-exe");
    let nameless = |file_name: &str| {
        let exe = folder.0.join(file_name);
        std::fs::write(&exe, "no version info").unwrap();
        exe
    };
    set_saved_own_names(vec![
        ("Known365".to_string(), "Known365".to_string()),
        ("odd365".to_string(), "charmap".to_string()),
        ("msinfo32".to_string(), "msinfo32".to_string()),
        ("plain365".to_string(), String::new()),
    ]);
    // An app with another name inside, whether the picked one had a name or not.
    for (label, file_name) in [("Known365", "known365.exe"), ("plain365", "plain365.exe")] {
        let exe = renamed_charmap(&folder, file_name);
        assert_eq!(
            origin_of(&[], &[label], &exe),
            Some(EntryOrigin::Allowlist),
            "{file_name}"
        );
    }
    // The picked app without a name.
    assert_eq!(
        origin_of(&[], &["plain365"], &nameless("plain365.exe")),
        None
    );
    assert_eq!(
        origin_of(&[], &["Known365"], &nameless("known365.exe")),
        Some(EntryOrigin::Allowlist)
    );
    // Not known to have a name: the file name counts, as before.
    assert_eq!(
        origin_of(&[], &["unknown365"], &nameless("unknown365.exe")),
        None
    );
    // A file that cannot be read, and a part of Windows.
    let exe = folder.0.join("known365.exe");
    assert_eq!(
        origin_of(&[], &["Known365"], &exe.join("known365.exe")),
        None
    );
    assert_eq!(
        origin_of(&[], &["msinfo32"], &in_system32("msinfo32.exe")),
        None
    );
    // The app that was picked, under any file name.
    let exe = renamed_charmap(&folder, "work365.exe");
    assert_eq!(origin_of(&[], &["odd365"], &exe), None);
    assert_eq!(
        origin_of(&["odd365"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
    assert_eq!(origin_of(&["Known365"], &[], &exe), None);
}

#[cfg(target_os = "windows")]
#[test]
fn a_replaced_exe_does_not_get_the_old_answer() {
    let folder = TestFolder::new("replaced-exe");
    let exe = renamed_charmap(&folder, "app.exe");
    assert_eq!(
        origin_of(&["charmap"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
    std::fs::copy(in_system32("find.exe"), &exe).unwrap();
    assert_eq!(origin_of(&["charmap"], &[], &exe), None);
    assert_eq!(
        origin_of(&["find"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
}

#[cfg(target_os = "windows")]
#[test]
fn renaming_an_exe_while_it_runs_does_not_unblock_it() {
    // The watcher can still have the path the app was started from.
    let folder = TestFolder::new("running-exe");
    let exe = renamed_charmap(&folder, "harmless.exe");
    assert_eq!(
        origin_of(&["charmap"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
    std::fs::rename(&exe, folder.0.join("other.exe")).unwrap();
    assert_eq!(
        origin_of(&["charmap"], &[], &exe),
        Some(EntryOrigin::Blocklist)
    );
}

#[test]
fn label_matches_executable_filename_when_display_name_differs() {
    // Regression for #296: the macOS app picker stores CFBundleExecutable
    // ("sublime_text", "digital-habits-planner"), while allow-mode checks
    // pass NSRunningApplication.localizedName ("Sublime Text", "Digital Habits
    // Planner") as `proc_name`. Matching the executable basename keeps these
    // explicitly allowed apps from being terminated.
    let sublime_exe =
        std::path::Path::new("/Applications/Sublime Text.app/Contents/MacOS/sublime_text");
    assert!(process_matches_app_label(
        "sublime_text",
        "Sublime Text",
        Some(sublime_exe)
    ));
    assert!(process_matches_app_label(
        "SUBLIME_TEXT",
        "Sublime Text",
        Some(sublime_exe)
    ));
    assert!(!process_matches_app_label(
        "sublime",
        "Sublime Text",
        Some(sublime_exe)
    ));

    let planner_exe = std::path::Path::new(
        "/Applications/Digital Habits Planner.app/Contents/MacOS/digital-habits-planner",
    );
    assert!(process_matches_app_label(
        "digital-habits-planner",
        "Digital Habits Planner",
        Some(planner_exe)
    ));
    assert!(!process_matches_app_label(
        "planner",
        "Digital Habits Planner",
        Some(planner_exe)
    ));

    // Windows-style executable basename with `.exe` suffix still matches a bare label.
    let win_exe = std::path::Path::new("chrome.exe");
    assert!(process_matches_app_label(
        "Chrome",
        "Google Chrome",
        Some(win_exe)
    ));
    assert!(process_matches_app_label(
        "chrome.exe",
        "Google Chrome",
        Some(win_exe)
    ));
}

#[test]
fn allow_mode_keeps_app_matched_by_bundle_executable_name() {
    let allowed = vec!["sublime_text".to_string()];
    let exe = std::path::Path::new("/Applications/Sublime Text.app/Contents/MacOS/sublime_text");
    assert_eq!(
        current_entry_origin(&[], &allowed, true, "Sublime Text", Some(exe)),
        None
    );
}

#[test]
fn allow_check_spans_the_whole_allowed_list() {
    let allowed = vec!["Safari".to_string(), "Notes".to_string()];
    assert!(process_is_allowed(&allowed, "Notes", None));
    assert!(!process_is_allowed(&allowed, "Slack", None));
    assert!(!process_is_allowed(&[], "Notes", None));
}

// ---- phase machine ----------------------------------------------

#[test]
fn awaiting_ack_never_advances_on_its_own() {
    // The Let's go overlay must wait for the user however long it takes;
    // an elapsed timer here would quit an app with no warning shown.
    let now = Instant::now();
    assert_eq!(
        next_pid_step(&PidPhase::AwaitingUserAck, now),
        PidStep::Hold
    );
    assert_eq!(
        next_pid_step(&PidPhase::AwaitingUserAck, now + Duration::from_secs(3600)),
        PidStep::Hold
    );
}

#[test]
fn prequit_holds_until_its_deadline() {
    let now = Instant::now();
    let phase = PidPhase::PreQuit {
        quit_at: now + PREQUIT_DURATION,
    };
    assert_eq!(next_pid_step(&phase, now), PidStep::Hold);
    assert_eq!(
        next_pid_step(&phase, now + PREQUIT_DURATION - Duration::from_millis(1)),
        PidStep::Hold
    );
    // The deadline itself fires — `now < quit_at` is the hold condition.
    assert_eq!(
        next_pid_step(&phase, now + PREQUIT_DURATION),
        PidStep::Enforce
    );
}

#[test]
fn grace_windows_are_long_enough_to_be_usable() {
    // Guards against a zero/near-zero constant slipping in: the whole
    // point of the state machine is that the user gets time to save.
    assert!(PREQUIT_DURATION >= Duration::from_secs(10));
    assert!(POSTQUIT_GRACE >= Duration::from_secs(5));
}

// ---- mid-block sightings ----------------------------------------

#[test]
fn pending_quit_follows_the_current_effective_policy() {
    let blocked = vec!["Slack".to_string()];
    let allowed = vec!["Notes".to_string()];
    assert_eq!(
        current_entry_origin(&blocked, &allowed, false, "Slack", None),
        Some(EntryOrigin::Blocklist)
    );
    // Stopping Slack's space cancels its timer even while Notes stays blocked.
    assert_eq!(
        current_entry_origin(&allowed, &[], false, "Slack", None),
        None
    );
    // The remaining allow policy still blocks Slack, but allows Notes.
    assert_eq!(
        current_entry_origin(&[], &allowed, true, "Slack", None),
        Some(EntryOrigin::Allowlist)
    );
    assert_eq!(
        current_entry_origin(&[], &allowed, true, "Notes", None),
        None
    );
    // A new allowlist can allow an app already in a countdown.
    assert_eq!(
        current_entry_origin(&[], &blocked, true, "Slack", None),
        None
    );
    // Explicit blocks still win, even if an overlapping allowlist names Slack.
    assert_eq!(
        current_entry_origin(&blocked, &blocked, true, "Slack", None),
        Some(EntryOrigin::Blocklist)
    );
    assert_eq!(
        current_entry_origin(&[], &allowed, false, "Slack", None),
        None
    );
    assert_eq!(current_entry_origin(&[], &[], true, "Slack", None), None);
    assert_eq!(
        current_entry_origin(&[], &allowed, true, "msiexec.exe", None),
        None
    );
}

#[cfg(target_os = "windows")]
#[test]
fn stopping_one_block_cancels_its_tracked_app_while_another_block_remains() {
    // Use this test process with deadlines far in the future: sweeping cannot
    // send a quit or kill signal. The unrelated name matches no real process.
    // Previously the fallback advancement loop kept this PID indefinitely,
    // even though the effective policy no longer blocked it.
    let pid = sysinfo::Pid::from_u32(std::process::id());
    let apps = Arc::new(RwLock::new(HashSet::from([
        "__dh_unrelated_test_app__".to_string()
    ])));
    let allowed = Arc::new(RwLock::new(HashSet::new()));
    let pending = Arc::new(Mutex::new(HashSet::new()));
    let mut sys = sysinfo::System::new();
    let later = Instant::now() + Duration::from_secs(3600);
    for phase in [
        PidPhase::AwaitingUserAck,
        PidPhase::PreQuit { quit_at: later },
    ] {
        let mut entries = HashMap::from([(
            pid,
            PidEntry {
                matched_name: "Previously blocked app".to_string(),
                phase,
                warning_raised: false,
            },
        )]);
        sweep(
            None,
            &apps,
            &allowed,
            &AtomicBool::new(false),
            &pending,
            &mut entries,
            &mut sys,
        );
        assert!(
            sys.process(pid).is_some(),
            "test process must still be alive"
        );
        assert!(
            entries.is_empty(),
            "stopped block left a stale quit timer: {entries:?}"
        );
    }
}

#[test]
fn stopping_blocklist_while_allowlist_remains_drops_its_countdown() {
    // Allow mode hides non-allowed apps instead of quitting them. Once an
    // explicit blocklist stops, any pending quit countdown for that app must
    // be dropped even while an allowlist stays active.
    let blocked = vec!["Slack".to_string()];
    let allowed = vec!["Notes".to_string()];
    assert!(should_keep_countdown(
        &blocked, &allowed, true, "Slack", None
    ));
    assert!(!should_keep_countdown(&[], &allowed, true, "Slack", None));
    // Explicit blocklist still wins on overlap, even if Slack is also allowed.
    assert!(should_keep_countdown(
        &blocked, &blocked, true, "Slack", None
    ));
}

#[test]
fn window_events_stop_the_fast_allowlist_poll_without_slowing_anything_else() {
    let windows = Some(WINDOW_EVENTS_SAFETY_NET);
    // Quiet allow mode no longer sweeps every 350 ms once the hooks are in.
    let idle = next_poll_interval(false, true, 0, windows);
    assert_eq!(idle, WINDOW_EVENTS_SAFETY_NET);
    assert!(idle > POLL_INTERVAL_ALLOWLIST_FAST);
    // A foreground change still gets the fast follow-up burst.
    assert_eq!(
        next_poll_interval(false, true, ALLOWLIST_BURST_TICKS, windows),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    // The hooks do not report a process starting, so a blocked app must be
    // noticed no later than it was without them.
    assert_eq!(
        next_poll_interval(false, false, 0, windows),
        next_poll_interval(false, false, 0, None)
    );
    // Countdowns keep their own cadence.
    assert_eq!(
        next_poll_interval(true, true, 0, windows),
        POLL_INTERVAL_ACTIVE
    );
}

fn tracked(phase: PidPhase) -> PidEntry {
    PidEntry {
        matched_name: "Notepad".into(),
        phase,
        warning_raised: false,
    }
}

#[test]
fn an_app_awaiting_acknowledgement_or_quit_keeps_the_active_cadence() {
    let now = Instant::now();
    assert!(!has_active_entries(&HashMap::new(), true));
    for phase in [
        PidPhase::AwaitingUserAck,
        PidPhase::PreQuit { quit_at: now },
    ] {
        let entries = HashMap::from([(sysinfo::Pid::from_u32(1), tracked(phase))]);
        assert!(has_active_entries(&entries, true), "{entries:?}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn a_minimized_blocked_app_does_not_hold_the_active_cadence() {
    let interval = |entries: &HashMap<sysinfo::Pid, PidEntry>, events: Option<Duration>| {
        next_poll_interval(
            has_active_entries(entries, events.is_some()),
            false,
            0,
            events,
        )
    };
    let hooks = Some(WINDOW_EVENTS_SAFETY_NET);
    let mut entries = HashMap::from([(
        sysinfo::Pid::from_u32(1),
        tracked(PidPhase::Windows(Default::default())),
    )]);
    assert_eq!(interval(&entries, hooks), WINDOW_EVENTS_SAFETY_NET);
    // Nothing reports a restore without the hooks.
    assert_eq!(interval(&entries, None), POLL_INTERVAL_ACTIVE);

    // One app still being enforced keeps the whole loop on the fast cadence.
    entries.insert(
        sysinfo::Pid::from_u32(2),
        tracked(PidPhase::PreQuit {
            quit_at: Instant::now(),
        }),
    );
    assert_eq!(interval(&entries, hooks), POLL_INTERVAL_ACTIVE);
}

#[test]
fn allowlist_poll_cadence_bursts_after_event_wake_then_returns_to_safety_net() {
    let mac = Some(EVENTED_SAFETY_NET);
    // Evented (macOS): short burst catches apps whose window maps slightly
    // after launch, then settles back to EVENTED_SAFETY_NET when quiet.
    assert_eq!(
        next_poll_interval(false, true, ALLOWLIST_BURST_TICKS, mac),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    assert_eq!(next_poll_interval(false, true, 0, mac), EVENTED_SAFETY_NET);
    // No events (install failed): fast steady-state allowlist poll so Alt-Tab
    // bounces promptly, normal idle poll when no allowlist is active.
    assert_eq!(
        next_poll_interval(false, true, 0, None),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    assert_eq!(next_poll_interval(false, false, 0, None), POLL_INTERVAL);
    // Active blocklist quit countdown keeps its 1 s cadence.
    assert_eq!(
        next_poll_interval(true, true, ALLOWLIST_BURST_TICKS, mac),
        POLL_INTERVAL_ACTIVE
    );
}

// ---- allow mode: things that must never be closed -----------------

#[test]
fn the_shared_windows_app_frame_is_never_a_target() {
    // Every Store-style app's window (Settings, Calculator, Photos…) belongs
    // to this one host process. Killing it closes all of them at once,
    // allowed apps included.
    assert!(is_protected_app_name("ApplicationFrameHost.exe"));
    assert!(is_protected_app_name("applicationframehost"));
}

#[test]
fn allow_mode_never_closes_an_installer_or_a_disk_operation() {
    use std::path::Path;
    // Interrupting these half-way can leave an install or a disk broken —
    // a cost out of all proportion to a focus block.
    let mac = [
        ("Installer", "/System/Library/CoreServices/Installer.app/Contents/MacOS/Installer"),
        ("Disk Utility", "/System/Applications/Utilities/Disk Utility.app/Contents/MacOS/Disk Utility"),
        (
            "Migration Assistant",
            "/System/Applications/Utilities/Migration Assistant.app/Contents/MacOS/Migration Assistant",
        ),
    ];
    for (name, exe) in mac {
        assert!(
            is_allow_mode_exempt(name, Some(Path::new(exe))),
            "{name} must be exempt"
        );
    }
    for name in ["msiexec.exe", "MSIEXEC.EXE", "wusa.exe"] {
        assert!(is_allow_mode_exempt(name, None), "{name} must be exempt");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_installer_is_exempt_under_a_localised_name() {
    use std::path::Path;
    // NSRunningApplication reports the *localised* name — "Installer" is
    // "Installationsprogram" in Danish — so the bundle path has to decide.
    assert!(is_allow_mode_exempt(
        "Installationsprogram",
        Some(Path::new("/System/Library/CoreServices/Installer.app")),
    ));
}

#[test]
fn allow_mode_exemption_does_not_swallow_ordinary_apps() {
    use std::path::Path;
    // Over-broad exemption is a silent hole in the block.
    for (name, exe) in [
        ("Safari", "/Applications/Safari.app/Contents/MacOS/Safari"),
        ("Slack", "/Applications/Slack.app/Contents/MacOS/Slack"),
        (
            "chrome.exe",
            "C:\\Program Files\\Google\\Chrome\\chrome.exe",
        ),
        (
            "Disk Utility Pro",
            "/Applications/Disk Utility Pro.app/Contents/MacOS/x",
        ),
    ] {
        assert!(
            !is_allow_mode_exempt(name, Some(Path::new(exe))),
            "{name} must not be exempt"
        );
    }
}

#[test]
fn the_exe_suffix_is_dropped_whatever_its_case() {
    assert_eq!(strip_exe_suffix("notepad.exe"), "notepad");
    assert_eq!(strip_exe_suffix("NOTEPAD.EXE"), "NOTEPAD");
    assert_eq!(strip_exe_suffix("Safari"), "Safari");
    assert_eq!(strip_exe_suffix(".exe"), "");
    assert_eq!(strip_exe_suffix("exe"), "exe");
    // Multi-byte names must not be split inside a character.
    assert_eq!(strip_exe_suffix("日本語"), "日本語");
    // A user's label matches the process however Windows cases it.
    assert!(process_matches_app_label("notepad", "NOTEPAD.EXE", None));
}

#[cfg(target_os = "windows")]
#[test]
fn a_window_title_loses_its_elevation_prefix() {
    // Windows prefixes an elevated window's title, so the card read
    // "Administrator: Windows PowerShell". Only the exact English prefix is
    // stripped: ": " is ordinary punctuation in titles ("Zoom: Meeting"), so
    // splitting on it generally would cut real names in half.
    assert_eq!(
        display_name_from_window_title("Administrator: Windows PowerShell", "powershell.exe"),
        "Windows PowerShell"
    );
    // The separator split still wins, and an unprefixed title is untouched.
    assert_eq!(
        display_name_from_window_title("Untitled - Paint", "mspaint.exe"),
        "Paint"
    );
    assert_eq!(
        display_name_from_window_title("Zoom: Meeting", "zoom.exe"),
        "Zoom: Meeting"
    );
}

#[test]
fn warning_layer_decrement_saturates_after_force_dismissal() {
    let layers = AtomicU32::new(2);
    assert_eq!(decrement_warning_layers(&layers), 2);
    assert_eq!(decrement_warning_layers(&layers), 1);
    assert_eq!(decrement_warning_layers(&layers), 0);
    assert_eq!(layers.load(Ordering::SeqCst), 0);

    layers.store(3, Ordering::SeqCst);
    layers.store(0, Ordering::SeqCst); // Force dismissal precedes late PID exits.
    assert_eq!(decrement_warning_layers(&layers), 0);
    assert_eq!(layers.load(Ordering::SeqCst), 0);
}

#[test]
fn concurrent_warning_exits_release_the_last_layer_once() {
    let layers = AtomicU32::new(4);
    let released = AtomicU32::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                if decrement_warning_layers(&layers) == 1 {
                    released.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    assert_eq!(layers.load(Ordering::SeqCst), 0);
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_upgrade_and_partition_utilities_are_exempt_in_allow_mode() {
    use std::path::Path;

    for (name, executable) in [
        (
            "Installer macOS Sonoma",
            "/Applications/Install macOS Sonoma.app/Contents/MacOS/InstallAssistant",
        ),
        (
            "Installer macOS Monterey",
            "/Volumes/Installer/Install macOS Monterey.app/Contents/MacOS/InstallAssistant",
        ),
        (
            "Assistant Boot Camp",
            "/System/Applications/Utilities/Boot Camp Assistant.app/Contents/MacOS/Boot Camp Assistant",
        ),
        (
            "Installation en cours",
            "/System/Library/CoreServices/Install in Progress.app/Contents/MacOS/Install in Progress",
        ),
    ] {
        assert_eq!(
            current_entry_origin(&[], &["Notes".into()], true, name, Some(Path::new(executable))),
            None,
            "{name} must not be closed in allow mode"
        );
    }

    for executable in [
        "/Applications/Install macOS Quiz.app/Contents/MacOS/Quiz",
        "/Applications/Updater.app/Contents/MacOS/InstallAssistant",
        "/Applications/Boot Camp Assistant.app/Contents/MacOS/Boot Camp Assistant",
    ] {
        assert_eq!(
            current_entry_origin(
                &[],
                &["Notes".into()],
                true,
                "Utility",
                Some(Path::new(executable))
            ),
            Some(EntryOrigin::Allowlist),
            "{executable} must still be blocked"
        );
    }

    assert_eq!(
        current_entry_origin(
            &["InstallAssistant".into()],
            &["Notes".into()],
            true,
            "InstallAssistant",
            Some(Path::new(
                "/Applications/Install macOS Sonoma.app/Contents/MacOS/InstallAssistant"
            )),
        ),
        Some(EntryOrigin::Blocklist),
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_upgrade_installer_and_accessibility_tools_are_exempt_in_allow_mode() {
    use std::path::Path;

    let system_root = std::env::var_os("SystemRoot").expect("Windows SystemRoot");
    let system_root = Path::new(&system_root);
    let own_exe = std::env::current_exe().expect("test executable path");
    let windows_drive = system_root.parent().expect("Windows system drive");
    let cases = [
        system_root.join("System32").join("Narrator.exe"),
        system_root.join("System32").join("Magnify.exe"),
        system_root.join("System32").join("osk.exe"),
        windows_drive.join(r"$WINDOWS.~BT\Sources\SetupHost.exe"),
        windows_drive.join(r"$WINDOWS.~BT\Sources\setup.exe"),
        own_exe.with_file_name("uninstall.exe"),
        std::env::temp_dir().join(r"~nsu.tmp\Au_.exe"),
        std::env::temp_dir().join(r"~nsu1F.tmp\Un.exe"),
        system_root.join(r"Temp\~nsu2.tmp\Un.exe"),
        Path::new(r"C:\Downloads\Windows11InstallationAssistant.exe").to_path_buf(),
        Path::new(r"C:\Downloads\Windows10Upgrade9252.exe").to_path_buf(),
        Path::new(r"C:\Program Files (x86)\WindowsInstallationAssistant\Windows10UpgraderApp.exe")
            .to_path_buf(),
        Path::new(r"C:\Downloads\Digital-Habits-Blocker_3.13.0_arm64-setup.exe").to_path_buf(),
        Path::new(r"C:\Downloads\redd-blocker_3.13.0_x64-setup.exe").to_path_buf(),
    ];

    for executable in &cases {
        let name = executable.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            current_entry_origin(&[], &["notepad".into()], true, name, Some(executable)),
            None,
            "{executable:?} must not be closed in allow mode"
        );
        assert_eq!(
            current_entry_origin(
                &[strip_exe_suffix(name).into()],
                &["notepad".into()],
                true,
                name,
                Some(executable)
            ),
            Some(EntryOrigin::Blocklist),
            "an explicit block must still apply to {executable:?}"
        );
    }

    for executable in [
        r"C:\Downloads\setup.exe",
        r"C:\Downloads\uninstall.exe",
        r"C:\Downloads\magnify.exe",
        r"C:\Downloads\osk.exe",
        r"C:\Downloads\OtherApp\~nsu.tmp\Au_.exe",
        r"C:\Downloads\Digital-Habits-Blocker_unrelated_x64-setup.exe",
        r"C:\Downloads\Digital-Habits-Blocker_3.13.0_x64-setup.exe.backup",
    ] {
        let executable = Path::new(executable);
        let name = executable.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            current_entry_origin(&[], &["notepad".into()], true, name, Some(executable)),
            Some(EntryOrigin::Allowlist),
            "{executable:?} must still be blocked"
        );
    }
}

// ---- explicit Windows blocks: which windows count --------------------

const ORDINARY_WINDOW: BlockWindowTraits = BlockWindowTraits {
    width: 800,
    height: 600,
    iconic: false,
    covered_by_owner: false,
    tool_or_noactivate: false,
    caption_or_taskbar: true,
};

#[test]
fn a_store_app_window_is_traced_to_the_app_not_the_shared_frame() {
    // Calculator (pid 20) shown inside ApplicationFrameHost.exe (pid 10).
    let frame = "ApplicationFrameWindow";
    assert_eq!(block_window_app_pid(10, frame, Some(20)), Some(20));
    // Minimized: the app's child window is detached. Never blame the host.
    assert_eq!(block_window_app_pid(10, frame, None), None);
    assert_eq!(block_window_app_pid(30, "Notepad", None), Some(30));
}

#[test]
fn an_explicit_block_counts_windows_allow_mode_would_skip() {
    assert!(is_block_window(ORDINARY_WINDOW));
    // Borderless, as games are. The title is deliberately not a criterion.
    assert!(is_block_window(BlockWindowTraits {
        caption_or_taskbar: false,
        ..ORDINARY_WINDOW
    }));
    // A main window that is styled as a tool window but has a title bar.
    assert!(is_block_window(BlockWindowTraits {
        tool_or_noactivate: true,
        ..ORDINARY_WINDOW
    }));
    // Minimized windows report a tiny rectangle and still count.
    assert!(is_block_window(BlockWindowTraits {
        width: 0,
        height: 0,
        iconic: true,
        ..ORDINARY_WINDOW
    }));
}

#[test]
fn toasts_dialogs_and_zero_sized_windows_do_not_escalate_a_block() {
    for skipped in [
        BlockWindowTraits {
            tool_or_noactivate: true,
            caption_or_taskbar: false,
            ..ORDINARY_WINDOW
        },
        BlockWindowTraits {
            covered_by_owner: true,
            ..ORDINARY_WINDOW
        },
        BlockWindowTraits {
            width: 0,
            height: 0,
            ..ORDINARY_WINDOW
        },
    ] {
        assert!(!is_block_window(skipped));
    }
}

/// `(pid, parent, started, exe, blocked)`
type Row = (u32, u32, u64, &'static str, bool);

fn responsible(pid: u32, rows: &[Row]) -> u32 {
    responsible_pid(pid, |wanted| {
        rows.iter().find(|r| r.0 == wanted).map(|r| ProcessLink {
            parent: Some(r.1),
            started: r.2,
            exe: Some(Path::new(r.3)),
            blocked: r.4,
        })
    })
}

#[test]
fn a_bundled_helper_window_belongs_to_the_blocked_app() {
    const STEAM: &str = r"C:\Program Files (x86)\Steam\steam.exe";
    const HELPER: &str = r"c:\program files (x86)\steam\bin\cef\cef.win7x64\steamwebhelper.exe";
    let steam = (10, 1, 100, STEAM, true);
    assert_eq!(responsible(20, &[steam, (20, 10, 101, HELPER, false)]), 10);
    // Through a helper of the helper as well.
    let nested = [
        steam,
        (20, 10, 101, HELPER, false),
        (30, 20, 102, HELPER, false),
    ];
    assert_eq!(responsible(30, &nested), 10);
    // A process that is itself blocked answers for its own windows.
    assert_eq!(responsible(20, &[steam, (20, 10, 101, HELPER, true)]), 20);
    // Not blocked at all.
    let unblocked = [(10, 1, 100, STEAM, false), (20, 10, 101, HELPER, false)];
    assert_eq!(responsible(20, &unblocked), 20);
}

#[test]
fn shared_installation_does_not_make_another_app_a_helper() {
    let outlook = r"C:\Program Files\Microsoft Office\root\Office16\OUTLOOK.EXE";
    let word = r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE";
    let rows = [(10, 1, 100, outlook, true), (20, 10, 101, word, false)];
    assert_eq!(responsible(20, &rows), 20);
}

#[test]
fn a_block_does_not_spread_to_other_apps_the_blocked_one_started() {
    let steam = r"C:\Program Files (x86)\Steam\steam.exe";
    let rows = |app, child, child_started| {
        [
            (10, 1, 100, app, true),
            (20, 10, child_started, child, false),
        ]
    };
    for (app, child) in [
        (steam, r"C:\Program Files (x86)\Steam\bin\other.exe"),
        (steam, r"D:\Steam\bin\steamwebhelper.exe"),
        (
            steam,
            r"C:\Program Files (x86)\Steam\steamapps\steamwebhelper.exe",
        ),
        // A browser opened for a link.
        (
            r"C:\Users\a\AppData\Local\slack\slack.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ),
        // A folder name that only starts the same.
        (r"C:\Apps\Chat\chat.exe", r"C:\Apps\ChatTools\other.exe"),
        // A game: an app of its own, although it lives below Steam.
        (
            steam,
            r"C:\Program Files (x86)\Steam\steamapps\common\Game\game.exe",
        ),
        // Shared folders say nothing about who a program belongs to.
        (r"C:\Windows\System32\a.exe", r"C:\Windows\System32\b.exe"),
        (r"D:\a.exe", r"D:\b.exe"),
    ] {
        assert_eq!(responsible(20, &rows(app, child, 101)), 20, "{child}");
    }
    // A parent PID that was reused after the child started.
    let helper = r"C:\Program Files (x86)\Steam\steamwebhelper.exe";
    assert_eq!(responsible(20, &rows(steam, helper, 99)), 20);
}

#[test]
fn the_hide_rule_covers_named_apps_and_everything_outside_an_allow_list() {
    let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let (allowed, hidden) = (list(&["Notes", "Slack"]), list(&["Slack"]));

    let named = HideRule::new(false, &[], &hidden);
    assert!(named.active());
    assert!(named.hides("Slack", None));
    assert!(!named.hides("Notes", None));

    // A named app is hidden even where the allow list lets it through.
    let both = HideRule::new(true, &allowed, &hidden);
    assert!(both.hides("Slack", None) && both.names("Slack", None));
    assert!(both.hides("Mail", None) && !both.names("Mail", None));
    assert!(!both.hides("Notes", None));
    // An installer is spared from "everything else", but not when named.
    assert!(!both.hides("Installer", None));
    let installer = list(&["Installer"]);
    assert!(HideRule::new(false, &[], &installer).hides("Installer", None));

    // An allow list with no apps in it is no app rule at all.
    assert!(!HideRule::new(true, &[], &[]).active());
}

/// Blocked apps used to get SIGTERM as soon as they were seen mid-block, and
/// SIGKILL ten seconds after a countdown. Now there is no countdown either.
#[cfg(target_os = "macos")]
#[test]
fn a_blocked_app_on_macos_is_never_quit_and_never_warned_about() {
    let name = format!("dh-hide-test-{}", std::process::id());
    let copy = std::env::temp_dir().join(&name);
    std::fs::copy("/bin/sleep", &copy).unwrap();
    // macOS kills a copy of a system program that keeps its old signature.
    let signed = std::process::Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&copy)
        .output();
    assert!(signed.is_ok_and(|out| out.status.success()));
    let mut child = std::process::Command::new(&copy).arg("30").spawn().unwrap();

    let apps = Arc::new(RwLock::new(HashSet::from([name.clone()])));
    let allowed = Arc::new(RwLock::new(HashSet::new()));
    // Just added to the blocked set, as when a block starts.
    let pending = Arc::new(Mutex::new(HashSet::from([name])));
    let mut entries = HashMap::new();
    let mut sys = sysinfo::System::new();
    for _ in 0..2 {
        sweep(
            None,
            &apps,
            &allowed,
            &AtomicBool::new(false),
            &pending,
            &mut entries,
            &mut sys,
        );
    }
    assert!(
        entries.is_empty(),
        "a start warning was raised: {entries:?}"
    );
    std::thread::sleep(Duration::from_millis(300));
    let still_running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&copy);
    assert!(still_running, "a blocked app was quit");
}

#[cfg(target_os = "macos")]
#[test]
fn a_helper_inside_a_blocked_app_is_not_asked_to_quit() {
    let hidden = vec!["Claude".to_string(), "Google Chrome".to_string()];
    let rule = HideRule::new(false, &[], &hidden);
    for (name, exe) in [
        (
            "Claude Helper",
            "/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper",
        ),
        (
            "Google Chrome Helper",
            "/Applications/Google Chrome.app/Contents/Frameworks/F.framework/Versions/1/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper",
        ),
    ] {
        assert!(!rule.names_menu_bar_app(name, Some(std::path::Path::new(exe))));
    }
    // A menu-bar app that is blocked itself still is, wherever it lies.
    let hidden = vec!["Tray".to_string()];
    let rule = HideRule::new(false, &[], &hidden);
    for exe in [
        "/Applications/Tray.app/Contents/MacOS/tray-bin",
        "/Applications/Suite.app/Contents/Library/Tray.app/Contents/MacOS/tray-bin",
    ] {
        assert!(rule.names_menu_bar_app("Tray", Some(std::path::Path::new(exe))));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn unavailable_appkit_quit_does_not_signal_the_process() {
    // This child has no NSRunningApplication, so AppKit cannot deliver a quit.
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = sysinfo::Pid::from_u32(child.id());
    request_graceful_quit(pid, "sleep");
    std::thread::sleep(Duration::from_millis(300));
    let exit = child.try_wait().unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        exit.is_none(),
        "failed AppKit quit terminated child: {exit:?}"
    );
}
