const COMMANDS: &[&str] = &[
    "request_authorization",
    "check_authorization",
    "block_websites",
    "unblock_websites",
    "block_apps",
    "unblock_apps",
    "refresh_activity_tokens",
    "screentime_start_block",
    "screentime_clear_block",
    "screentime_clear_manual_block",
    "screentime_clear_schedule_block",
    "schedule_block",
    "set_schedules",
    "unschedule_block",
    "register_one_off_activity",
    "set_resume_payload",
    "cancel_resume",
    "set_block_end_state",
    "show_activity_picker",
    "set_start_warnings",
    "check_notification_permission",
    "request_notification_permission",
    "open_notification_settings",
    "opening_pause",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).ios_path("ios").build();
}
