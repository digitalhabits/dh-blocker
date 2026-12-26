export const UPDATE_MANIFEST_URL = 'https://digitalhabits.github.io/dh-blocker/latest-classroom-versions.json';
// Classroom was never released as ReDD Blocker, so the rename notice does not apply.
export const SHOWS_REBRAND_NOTICE = false;
// Classroom blocks through Automation and Accessibility only, never the
// extension: both editions would otherwise compete for the one browser
// connection. Mirrors src-tauri/src/blocking_method.rs.
export const AUTOMATION_ONLY = true;
// No visual week calendar; schedules still work.
export const WEEK_CALENDAR = false;
