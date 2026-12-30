// Foundation-only tests for ScheduleBlockData's time rules, which the monitor
// extension enforces. Run by scripts/ci/test-ios-schedule-data.sh.
//
// What these protect:
// - A start callback can arrive a moment before its minute; read then, the window
//   looked unopened and the block was cleared with no retry. A start within the
//   tolerance must be evaluated at the start; pauses and windows are unchanged.
// - Equal start and end is "all day on its days" in the app (shown as 24/7); the
//   extension read it as overnight.

import Foundation

@main
struct ScheduleDataTests {
    private static var failures = 0
    private static var checks = 0

    private static func check(_ condition: Bool, _ name: String) {
        checks += 1
        if !condition { failures += 1 }
        print("\(condition ? "ok  " : "FAIL") \(name)")
    }

    // 5 Oct 2026 is a Monday (Mon=0 in the stored day list).
    private static func at(_ hour: Int, _ minute: Int, _ second: Int = 0, ns: Int = 0, day: Int = 6) -> Date {
        Calendar.current.date(from: DateComponents(
            year: 2026, month: 10, day: day, hour: hour, minute: minute, second: second, nanosecond: ns
        ))!
    }

    private static func entry(
        _ start: (Int, Int)?, _ end: (Int, Int)?, days: [Int]? = nil, paused: Bool = false
    ) -> ScheduleBlockData {
        ScheduleBlockData(
            domains: [], appTokenData: ["app"], categoryTokenData: [], days: days,
            startHour: start?.0, startMinute: start?.1, endHour: end?.0, endMinute: end?.1,
            isPaused: paused ? true : nil
        )
    }

    private static func enforcesOnStart(_ entry: ScheduleBlockData, now: Date) -> Bool {
        entry.isActiveNow(now: entry.startCallbackEvaluationTime(now: now))
    }

    private static func checkOrphanedManualRestarts() {
        let suite = "ManualRestartsTest.\(UUID())"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let marker = Data([1])
        defaults.set(marker, forKey: resumePayloadKeyPrefix + "saved-pause")
        defaults.set(marker, forKey: resumePayloadKeyPrefix + "removed-block")
        defaults.set(marker, forKey: multiScheduleDataKey)

        let removed = SharedManualBlockStore.removeOrphanedResumePayloads(retaining: ["saved-pause"], defaults: defaults)
        check(removed == ["removed-block"] && defaults.data(forKey: resumePayloadKeyPrefix + "removed-block") == nil,
              "a removed block's restart is dropped")
        check(defaults.data(forKey: resumePayloadKeyPrefix + "saved-pause") == marker,
              "a saved timed pause keeps its restart")
        check(defaults.data(forKey: multiScheduleDataKey) == marker, "schedules are left alone")
    }

    static func main() {
        checkOrphanedManualRestarts()

        let allow = ScheduleBlockData(domains: ["docs.invalid"], appTokenData: ["token"],
                                      categoryTokenData: [], days: nil, mode: "allowlist")
        let deny = ScheduleBlockData(domains: ["docs.invalid"], appTokenData: ["token"],
                                     categoryTokenData: [], days: nil)
        if case .allExcept(let sites) = IOSPolicyResolver.effectiveWebPolicy(entries: [allow, deny]) {
            check(sites.isEmpty, "no website exceptions survive complete overlap")
        } else { check(false, "complete overlap must keep website allow mode") }
        if case .allExcept(let apps) = IOSPolicyResolver.effectiveAppPolicy(entries: [allow, deny]) {
            check(apps.isEmpty, "no app exceptions survive complete overlap")
        } else { check(false, "complete overlap must keep app allow mode") }

        let excess = (0..<70).map { String($0) }
        for (domains, apps) in [(excess, [String]()), ([String](), excess)] {
            check(IOSPolicyResolver.manualLimitError(domains: domains, apps: apps, isStop: false) != nil,
                  "reject a new over-limit allowlist")
            check(IOSPolicyResolver.manualLimitError(domains: domains, apps: apps, isStop: true) == nil,
                  "allow a stop despite existing excess")
        }

        // Start-callback tolerance
        let morning = entry((11, 0), (13, 0))
        let early = at(10, 59, 52)
        check(morning.isEnforced(now: early, observedStart: at(11, 0)), "launch preserves an early callback")
        check(!morning.isEnforced(now: early, observedStart: nil), "no speculative early start")
        check(!morning.isEnforced(now: early, observedStart: at(11, 0, day: 5)), "ignore yesterday's callback")
        check(!entry((11, 0), (13, 0), paused: true).isEnforced(now: early, observedStart: at(11, 0)),
              "a pause overrides an early callback")
        check(enforcesOnStart(morning, now: at(10, 59, 59, ns: 800_000_000)), "start 0.2 s early enforces")
        check(enforcesOnStart(morning, now: at(10, 59, 51)), "start 9 s early enforces")
        check(enforcesOnStart(morning, now: at(10, 59, 50)), "start exactly at the tolerance enforces")
        check(!enforcesOnStart(morning, now: at(10, 59, 30)), "start 30 s early is left to the clock")
        check(enforcesOnStart(morning, now: at(11, 0, 1)), "start on time enforces")
        check(morning.startCallbackEvaluationTime(now: at(11, 0, 1)) == at(11, 0, 1),
              "on-time start is evaluated at the callback time")
        check(morning.startCallbackEvaluationTime(now: at(10, 59, 30)) == at(10, 59, 30),
              "out-of-tolerance start is evaluated at the callback time")
        check(enforcesOnStart(entry((0, 0), (6, 0)), now: at(23, 59, 55, day: 5)), "midnight start 5 s early enforces")
        check(!enforcesOnStart(entry((11, 0), (13, 0), paused: true), now: at(10, 59, 59)),
              "early start does not override a pause")
        check(entry(nil, nil).startCallbackEvaluationTime(now: at(10, 59, 59)) == at(10, 59, 59),
              "entry without a window is evaluated at the callback time")

        // Equal start and end
        let mondayAllDay = entry((9, 0), (9, 0), days: [0])
        check(mondayAllDay.isActiveNow(now: at(8, 0, day: 5)), "equal times: active before the time on its day")
        check(mondayAllDay.isActiveNow(now: at(20, 0, day: 5)), "equal times: active after the time on its day")
        check(!mondayAllDay.isActiveNow(now: at(8, 0, day: 6)), "equal times: not active the next morning")
        check(entry((0, 0), (0, 0), days: [0, 1, 2, 3, 4, 5, 6]).isActiveNow(now: at(13, 30, day: 7)),
              "00:00 to 00:00 every day: active at any time")
        check(entry((9, 0), (9, 0), days: []).isActiveNow(now: at(8, 0, day: 6)),
              "equal times without a day filter: active")

        // Unchanged windows, so the equal-times rule cannot leak into them
        let office = entry((9, 0), (17, 0), days: [0])
        check(office.isActiveNow(now: at(12, 0, day: 5)), "same-day window: active inside")
        check(!office.isActiveNow(now: at(18, 0, day: 5)), "same-day window: inactive after")
        let overnight = entry((22, 0), (6, 0), days: [0])
        check(overnight.isActiveNow(now: at(5, 0, day: 6)), "overnight window: active the next morning")
        check(!overnight.isActiveNow(now: at(7, 0, day: 6)), "overnight window: inactive after its end")

        print("\(checks - failures)/\(checks) passed")
        if failures > 0 { exit(1) }
    }
}
