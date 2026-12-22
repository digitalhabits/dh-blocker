//! Desktop allow-mode lifetime rules, shared by live readers and persistence.

use serde_json::Value;
use std::collections::HashSet;

// Match src/allow-expiry.js. Clamp small WebView clock differences to now
// so a just-started session is enforced immediately without extending it.
const START_SKEW_MS: u64 = 5_000;
const MAX_ALLOWLIST_MS: u64 = 24 * 60 * 60 * 1000;

/// Cap overlapping manual allow blocks together, including paused blocks.
/// The earliest original start and earliest requested end bound the entire
/// overlap. Use the original intervals to identify a group even after its
/// cap has passed, so an old later-ending block cannot restart enforcement
/// merely because the earliest block has expired.
///
/// Invalid, far-future and expired allow blocks fail towards releasing
/// allow-mode enforcement. Blocklist-mode entries are left untouched.
pub(crate) fn normalise_allowlist_data(data: &mut Value, now_ms: u64) -> bool {
    let allow_ids: HashSet<String> = data["blocklists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|list| {
            list["mode"]
                .as_str()
                .is_some_and(crate::native_host::blocklist_mode_is_allowlist)
        })
        .filter_map(|list| list["id"].as_str().map(String::from))
        .collect();
    let is_allow = |record: &Value| {
        record["blocklistId"]
            .as_str()
            .is_some_and(|id| allow_ids.contains(id))
    };
    if allow_ids.is_empty() {
        return false;
    }

    let mut changed = false;
    if let Some(schedules) = data.get_mut("schedules").and_then(Value::as_array_mut) {
        let count = schedules.len();
        schedules.retain(|record| !is_allow(record));
        changed |= schedules.len() != count;
    }

    let Some(active) = data.get_mut("activeBlocks").and_then(Value::as_array_mut) else {
        return changed;
    };
    let count = active.len();
    active.retain_mut(|record| {
        if !is_allow(record) {
            return true;
        }
        let (Some(start), Some(end)) = (record["startTime"].as_u64(), record["endTime"].as_u64())
        else {
            return false;
        };
        if start == 0 || start > now_ms.saturating_add(START_SKEW_MS) || end <= start {
            return false;
        }
        if start > now_ms {
            record["startTime"] = Value::from(now_ms);
            changed = true;
        }
        true
    });
    changed |= active.len() != count;

    let mut intervals: Vec<(usize, u64, u64)> = active
        .iter()
        .enumerate()
        .filter(|(_, record)| is_allow(record))
        .filter_map(|(index, record)| {
            Some((
                index,
                record["startTime"].as_u64()?,
                record["endTime"].as_u64()?,
            ))
        })
        .collect();
    intervals.sort_by_key(|&(_, start, _)| start);

    let mut group = 0;
    while group < intervals.len() {
        let (_, start, end) = intervals[group];
        let mut overlap_end = end;
        let mut cap = end.min(start.saturating_add(MAX_ALLOWLIST_MS));
        let mut next = group + 1;
        while next < intervals.len() && intervals[next].1 < overlap_end {
            let end = intervals[next].2;
            overlap_end = overlap_end.max(end);
            cap = cap.min(end);
            next += 1;
        }
        for &(index, _, end) in &intervals[group..next] {
            let record = &mut active[index];
            if end != cap {
                record["endTime"] = Value::from(cap);
                changed = true;
            }
            if record["isPaused"].as_bool() == Some(true)
                && record["pauseEndTime"].as_u64().unwrap_or(u64::MAX) > cap
            {
                record["pauseEndTime"] = Value::from(cap);
                changed = true;
            }
            if let Some(fields) = record.as_object_mut() {
                changed |= fields.remove("isAlwaysOn").is_some();
            }
        }
        group = next;
    }

    let count = active.len();
    active.retain(|record| !is_allow(record) || record["endTime"].as_u64().unwrap_or(0) > now_ms);
    changed |= active.len() != count;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn small_webview_clock_skew_is_clamped_without_extending_expiry() {
        let now = 100_000u64;
        for skew in [1, 5_000, 5_001] {
            let mut data = json!({
                "blocklists": [{"id": "a", "mode": "allowlist"}],
                "activeBlocks": [{"blocklistId": "a", "startTime": now + skew,
                                  "endTime": now + skew + MAX_ALLOWLIST_MS}]
            });
            assert!(normalise_allowlist_data(&mut data, now));
            if skew > 5_000 {
                assert_eq!(data["activeBlocks"], json!([]));
            } else {
                assert_eq!(data["activeBlocks"][0]["startTime"], now);
                assert_eq!(data["activeBlocks"][0]["endTime"], now + MAX_ALLOWLIST_MS);
            }
            assert!(!normalise_allowlist_data(&mut data, now));
        }
    }

    #[test]
    fn migration_caps_legacy_manual_blocks_and_removes_only_allow_schedules() {
        let now = 2 * MAX_ALLOWLIST_MS;
        let start = now - MAX_ALLOWLIST_MS / 2;
        let mut data = json!({
            "blocklists": [
                {"id": "allow", "mode": "allowlist"},
                {"id": "block", "mode": "blocklist"}
            ],
            "activeBlocks": [
                {"id": "allow-1", "blocklistId": "allow", "startTime": start,
                 "endTime": u64::MAX, "isAlwaysOn": true, "isPaused": true,
                 "pauseEndTime": now + 60_000},
                {"id": "allow-2", "blocklistId": "allow", "startTime": now - 1,
                 "endTime": u64::MAX, "isAlwaysOn": true, "isPaused": true},
                {"id": "block-1", "blocklistId": "block", "startTime": 1,
                 "endTime": u64::MAX, "isAlwaysOn": true}
            ],
            "schedules": [{"blocklistId": "allow"}, {"blocklistId": "block"}]
        });
        let old_blocklist = data["activeBlocks"][2].clone();
        assert!(normalise_allowlist_data(&mut data, now));
        let active = data["activeBlocks"].as_array().unwrap();
        for record in &active[..2] {
            assert_eq!(record["endTime"], start + MAX_ALLOWLIST_MS);
            assert!(record.get("isAlwaysOn").is_none());
        }
        assert_eq!(active[0]["startTime"], start);
        assert_eq!(active[0]["pauseEndTime"], now + 60_000);
        assert_eq!(active[1]["pauseEndTime"], start + MAX_ALLOWLIST_MS);
        assert_eq!(active[2], old_blocklist);
        assert_eq!(data["schedules"], json!([{"blocklistId": "block"}]));
        assert!(!normalise_allowlist_data(&mut data, now));
        assert!(normalise_allowlist_data(
            &mut data,
            start + MAX_ALLOWLIST_MS
        ));
        assert_eq!(data["activeBlocks"], json!([old_blocklist]));
    }

    #[test]
    fn expired_raw_overlap_cannot_reappear_but_independent_session_can_run() {
        let now = 2 * MAX_ALLOWLIST_MS;
        let mut data = json!({
            "blocklists": [{"id": "allow", "mode": "allowlist"}],
            "activeBlocks": [
                {"id": "old-1", "blocklistId": "allow", "startTime": 1,
                 "endTime": now - 200},
                {"id": "old-2", "blocklistId": "allow", "startTime": now - 500,
                 "endTime": now - 100},
                {"id": "new", "blocklistId": "allow", "startTime": now - 50,
                 "endTime": now + 10_000},
                {"id": "future", "blocklistId": "allow", "startTime": now + 5001,
                 "endTime": now + 10_000},
                {"id": "invalid", "blocklistId": "allow", "endTime": now + 10_000}
            ]
        });
        assert!(normalise_allowlist_data(&mut data, now));
        assert_eq!(data["activeBlocks"].as_array().unwrap().len(), 1);
        assert_eq!(data["activeBlocks"][0]["id"], "new");
    }

    #[test]
    fn earliest_requested_end_caps_overlaps_even_before_twenty_four_hours() {
        let now = MAX_ALLOWLIST_MS;
        let mut data = json!({
            "blocklists": [{"id": "allow", "mode": "allowlist"}],
            "activeBlocks": [
                {"id": "first", "blocklistId": "allow", "startTime": now - 2_000,
                 "endTime": now + 1_000},
                {"id": "second", "blocklistId": "allow", "startTime": now - 1_000,
                 "endTime": now + 10_000}
            ]
        });
        assert!(normalise_allowlist_data(&mut data, now));
        assert_eq!(data["activeBlocks"][1]["endTime"], now + 1_000);
        assert!(normalise_allowlist_data(&mut data, now + 1_000));
        assert_eq!(data["activeBlocks"], json!([]));
    }
}
