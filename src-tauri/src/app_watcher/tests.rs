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

// The watcher's two dangerous behaviours are "force-quits the wrong
// process" and "force-quits the right process too early". Both are
// decided by pure functions — the protection list, the label matcher,
// and the phase machine — so they are asserted here directly.
//
// Not covered at this layer: `sweep` itself, which needs a live
// `sysinfo::Process` to enrol a PID and to call `kill()`. The enrolment
// rules (warning-eligible first sighting vs. silent mid-block PostQuit)
// stay with the manual checklist.

// ---- protection list --------------------------------------------

#[test]
fn protected_names_are_never_targets() {
    // Quitting any of these would either kill the blocker itself —
    // the one process that must survive to keep enforcing — or take
    // the desktop down with it.
    for name in [
        "Digital Habits Blocker",
        "Digital Habits: Blocker",
        "Digital Habits Classroom",
        "Digital Habits: Classroom",
        "Blocker Classroom",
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
fn prequit_holds_until_its_deadline_then_asks_for_a_polite_quit() {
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
        PidStep::RequestQuit
    );
}

#[test]
fn postquit_holds_through_the_grace_then_force_kills() {
    let now = Instant::now();
    let phase = PidPhase::PostQuit {
        kill_at: now + POSTQUIT_GRACE,
    };
    assert_eq!(next_pid_step(&phase, now), PidStep::Hold);
    assert_eq!(
        next_pid_step(&phase, now + POSTQUIT_GRACE - Duration::from_millis(1)),
        PidStep::Hold
    );
    assert_eq!(
        next_pid_step(&phase, now + POSTQUIT_GRACE),
        PidStep::ForceKill
    );
}

#[test]
fn the_full_sequence_gives_the_user_both_grace_windows() {
    // Walk warn -> polite quit -> SIGKILL the way a sweep would, and
    // check nothing escalates early. Shortening either window is a
    // user-visible regression (an app killed mid-save).
    let start = Instant::now();
    // User clicks "Let's go!" — `sweep` performs this transition.
    let mut phase = PidPhase::PreQuit {
        quit_at: start + PREQUIT_DURATION,
    };

    let mut t = start;
    while t < start + PREQUIT_DURATION {
        assert_eq!(
            next_pid_step(&phase, t),
            PidStep::Hold,
            "early quit at {t:?}"
        );
        t += Duration::from_secs(1);
    }
    let quit_at = start + PREQUIT_DURATION;
    assert_eq!(next_pid_step(&phase, quit_at), PidStep::RequestQuit);

    phase = PidPhase::PostQuit {
        kill_at: quit_at + POSTQUIT_GRACE,
    };
    let mut t = quit_at;
    while t < quit_at + POSTQUIT_GRACE {
        assert_eq!(
            next_pid_step(&phase, t),
            PidStep::Hold,
            "early kill at {t:?}"
        );
        t += Duration::from_secs(1);
    }
    assert_eq!(
        next_pid_step(&phase, quit_at + POSTQUIT_GRACE),
        PidStep::ForceKill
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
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
        PidPhase::PostQuit { kill_at: later },
    ] {
        let mut entries = HashMap::from([(
            pid,
            PidEntry {
                matched_name: "Previously blocked app".to_string(),
                phase,
                warning_raised: false,
                intention_only: false,
            },
        )]);
        sweep(
            None,
            &apps,
            &allowed,
            &Arc::new(RwLock::new(HashSet::new())),
            &AtomicBool::new(false),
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
fn stopping_blocklist_while_allowlist_remains_drops_quit_entry() {
    // Allow mode hides non-allowed apps instead of quitting them. Once an
    // explicit blocklist stops, any pending quit countdown for that app must
    // be dropped even while an allowlist stays active.
    let blocked = vec!["Slack".to_string()];
    let allowed = vec!["Notes".to_string()];
    assert!(should_keep_quit_entry(
        &blocked, &allowed, true, "Slack", None
    ));
    assert!(!should_keep_quit_entry(&[], &allowed, true, "Slack", None));
    // Explicit blocklist still wins on overlap, even if Slack is also allowed.
    assert!(should_keep_quit_entry(
        &blocked, &blocked, true, "Slack", None
    ));
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn stopping_allow_mode_cancels_its_intention_card_with_another_block_active() {
    let apps = Arc::new(RwLock::new(HashSet::from([
        "__dh_unrelated_test_app__".to_string()
    ])));
    let mut entries = HashMap::from([(
        allowlist_intention_pid(),
        PidEntry {
            matched_name: ALLOWLIST_INTENTION_NAME.to_string(),
            phase: PidPhase::AwaitingUserAck,
            warning_raised: false,
            intention_only: true,
        },
    )]);
    sweep(
        None,
        &apps,
        &Arc::new(RwLock::new(HashSet::new())),
        &Arc::new(RwLock::new(HashSet::new())),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        &Arc::new(Mutex::new(HashSet::new())),
        &mut entries,
        &mut sysinfo::System::new(),
    );
    assert!(
        entries.is_empty(),
        "stopped allow mode left its intention card"
    );
}

#[test]
fn blocklist_mode_quits_while_allow_mode_hides() {
    assert_eq!(
        enforcement_action_for(EntryOrigin::Blocklist),
        EnforcementAction::Quit
    );
    assert_eq!(
        enforcement_action_for(EntryOrigin::Allowlist),
        EnforcementAction::Hide
    );
}

#[test]
fn window_events_stop_the_fast_allowlist_poll_without_slowing_anything_else() {
    let windows = Some(WINDOW_EVENTS_SAFETY_NET);
    // Quiet allow mode no longer sweeps every 350 ms once the hooks are in.
    let idle = next_poll_interval(false, false, true, 0, windows);
    assert_eq!(idle, WINDOW_EVENTS_SAFETY_NET);
    assert!(idle > POLL_INTERVAL_ALLOWLIST_FAST);
    // A foreground change still gets the fast follow-up burst.
    assert_eq!(
        next_poll_interval(false, false, true, ALLOWLIST_BURST_TICKS, windows),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    // The hooks do not report a process starting, so a blocked app must be
    // noticed no later than it was without them.
    assert_eq!(
        next_poll_interval(false, false, false, 0, windows),
        next_poll_interval(false, false, false, 0, None)
    );
    // Countdowns and the block-start card keep their own cadences.
    assert_eq!(
        next_poll_interval(true, false, true, 0, windows),
        POLL_INTERVAL_ACTIVE
    );
    assert_eq!(
        next_poll_interval(false, true, true, 0, windows),
        Duration::from_millis(500)
    );
}

fn tracked(phase: PidPhase) -> PidEntry {
    PidEntry {
        matched_name: "Notepad".into(),
        phase,
        warning_raised: false,
        intention_only: false,
    }
}

#[test]
fn an_app_awaiting_acknowledgement_or_quit_keeps_the_active_cadence() {
    let now = Instant::now();
    assert!(!has_active_entries(&HashMap::new(), true));
    for phase in [
        PidPhase::AwaitingUserAck,
        PidPhase::PreQuit { quit_at: now },
        PidPhase::PostQuit { kill_at: now },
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
        next_poll_interval(false, false, true, ALLOWLIST_BURST_TICKS, mac),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    assert_eq!(
        next_poll_interval(false, false, true, 0, mac),
        EVENTED_SAFETY_NET
    );
    // No events (install failed): fast steady-state allowlist poll so Alt-Tab
    // bounces promptly, normal idle poll when no allowlist is active.
    assert_eq!(
        next_poll_interval(false, false, true, 0, None),
        POLL_INTERVAL_ALLOWLIST_FAST
    );
    assert_eq!(
        next_poll_interval(false, false, false, 0, None),
        POLL_INTERVAL
    );
    // Active blocklist quit countdown keeps its 1 s cadence.
    assert_eq!(
        next_poll_interval(true, false, true, ALLOWLIST_BURST_TICKS, mac),
        POLL_INTERVAL_ACTIVE
    );
}

// ---- allow mode: block start ------------------------------------

#[test]
fn an_allow_block_starting_arms_the_block_start_sweep() {
    // The watcher sees the transition in its own previous state: the
    // last policy had no allowlist, this one does. Nothing on the wire
    // ever says "newly started", so this is the only way the "save your
    // work" warning can fire for a manual or scheduled allow block.
    assert!(allowlist_block_started(false, false, true, false));
}

#[test]
fn an_unchanged_allow_policy_does_not_re_arm_the_sweep() {
    // The disk sync pushes the same policy every 2 s. Active→active must
    // stay quiet, otherwise the warning would be raised on every sync for
    // as long as the block runs.
    assert!(!allowlist_block_started(false, true, true, false));
    // Ending an allow block is not a start either.
    assert!(!allowlist_block_started(false, true, false, false));
    assert!(!allowlist_block_started(false, false, false, false));
}

#[test]
fn the_first_policy_after_start_is_baseline_not_a_transition() {
    // The app launched while an allow block was already running. Mirrors
    // the frontend's first-sync rule: what was open before we got here is
    // not something the user just did.
    assert!(!allowlist_block_started(true, false, true, false));
    assert!(!allowlist_block_started(true, false, false, false));
}

#[test]
fn the_explicit_newly_started_flag_still_arms_the_sweep() {
    // The wire contract is unchanged: a caller that says so is believed,
    // even when the derived state would not have counted it.
    assert!(allowlist_block_started(false, true, true, true));
    assert!(allowlist_block_started(true, false, true, true));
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

#[test]
fn repeated_kill_failures_stop_until_the_policy_changes() {
    let pid = sysinfo::Pid::from_u32(4_000_001);
    assert!(kill_allowed(pid));
    for _ in 0..MAX_KILL_FAILURES {
        note_kill_failure(pid, "elevated.exe");
    }
    assert!(
        !kill_allowed(pid),
        "gives up after {MAX_KILL_FAILURES} failures"
    );
    reset_kill_failures();
    assert!(kill_allowed(pid), "a policy change tries again");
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

#[test]
fn named_hidden_apps_are_hidden_and_never_enter_the_quit_countdown() {
    let none: Vec<String> = Vec::new();
    let hidden = vec!["Discord".to_string()];
    let allowed = vec!["Notes".to_string(), "Discord".to_string()];

    // Nothing named and no allow mode: the hide sweep has nothing to do.
    let idle = HideRule::new(false, &none, &none);
    assert!(!idle.active());
    assert!(!idle.hides("Discord", None));

    // Named apps alone: only they are hidden; everything else is left alone.
    let named = HideRule::new(false, &none, &hidden);
    assert!(named.active());
    assert!(named.hides("Discord", None));
    assert!(named.hides("discord.exe", None));
    assert!(!named.hides("Notes", None));

    // Allow mode alone is unchanged: everything outside the list is hidden.
    let allow = HideRule::new(true, &allowed, &none);
    assert!(allow.hides("Slack", None));
    assert!(!allow.hides("Discord", None));
    // An allow list with nothing on it is not allow mode.
    assert!(!HideRule::new(true, &none, &none).active());

    // Together, a named app is hidden even though the allow list has it.
    let both = HideRule::new(true, &allowed, &hidden);
    assert!(both.hides("Discord", None));
    assert!(both.hides("Slack", None));
    assert!(!both.hides("Notes", None));

    // A hidden app is not on the quit list, so no countdown or kill reaches it.
    assert!(!should_keep_quit_entry(
        &none, &none, false, "Discord", None
    ));
}

#[test]
fn the_hidden_notice_is_sent_once_while_an_app_stays_frontmost() {
    let last = std::sync::atomic::AtomicU32::new(0);
    assert!(first_hide_notice_for(&last, 41));
    // Still frontmost on the following sweeps: it did not hide.
    assert!(!first_hide_notice_for(&last, 41));
    assert!(!first_hide_notice_for(&last, 41));
    // Another app, then the first one again once nothing non-allowed was
    // frontmost in between.
    assert!(first_hide_notice_for(&last, 42));
    last.store(0, Ordering::SeqCst);
    assert!(first_hide_notice_for(&last, 41));
}

#[test]
fn a_covered_app_stays_covered_when_it_stops_looking_full_screen() {
    // Opening a menu in a full-screen app shifts its window, so the
    // full-screen check blinks. The cover must not come down for that.
    assert!(keep_or_start_cover(false, true));
    assert!(keep_or_start_cover(true, false));
    assert!(keep_or_start_cover(true, true));
    // An ordinary app that was never covered is only hidden.
    assert!(!keep_or_start_cover(false, false));
}

#[test]
fn a_classroom_allow_room_starts_without_the_block_start_card() {
    // A personal allow space starting shows the card, as before.
    assert!(start_card_due(false, true));
    // A room's allow list does not: the student just joined on purpose.
    assert!(!start_card_due(true, true));
    // Nothing started, nothing shown.
    assert!(!start_card_due(false, false));
    assert!(!start_card_due(true, false));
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
fn macos_own_windows_are_never_put_away() {
    let part = |path: &str| is_part_of_macos(Some(std::path::Path::new(path)));
    assert!(part(
        "/System/Library/CoreServices/SecurityAgent.app/Contents/MacOS/SecurityAgent"
    ));
    assert!(part("/usr/libexec/UserNotificationCenter"));
    assert!(is_part_of_macos(None));
    assert!(!part("/Applications/Codex.app/Contents/MacOS/Codex"));
    assert!(!part("/Users/sam/System/Codex.app/Contents/MacOS/Codex"));
}
