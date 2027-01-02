//
//  OpeningPauseStore.swift
//  State shared by the iOS app and its three Screen Time extensions. The same
//  file is in the Screen Time plugin; change the two together.
//
//  A paused app is shielded all the time, except for a while after
//  someone has sat through the countdown. `reconcile` is the one place
//  that turns this state into shields, so any process can call it at any time.
//

import DeviceActivity
import FamilyControls
import Foundation
import ManagedSettings

/// An app we can open after the pause. iOS does not tell us which app a token
/// stands for, so people choose or add the match themselves in the settings.
struct ReturnApp: Codable, Hashable, Identifiable {
    let name: String
    /// Such as "instagram://". Empty when we have no idea.
    let scheme: String

    var id: String { name }
    var url: URL? { scheme.isEmpty ? nil : URL(string: scheme) }

    /// Tidies a typed link: "spotify" and "spotify:" become "spotify://".
    /// Returns nil if it can't be a link.
    static func link(from input: String) -> String? {
        var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains(":") {
            // "example.com/page" is a web address, "spotify" is a scheme.
            text = text.contains(".") ? "https://" + text : text + "://"
        } else if text.hasSuffix(":") {
            text += "//"
        }
        guard let url = URL(string: text), let scheme = url.scheme, scheme.first?.isLetter == true else { return nil }
        if ["http", "https"].contains(scheme.lowercased()), URLComponents(string: text)?.host?.isEmpty != false { return nil }
        return text
    }

    /// Many apps use their own name as their link, so "Spotify" gives
    /// "spotify://". iOS can't tell us whether that is right without opening it.
    static func guessedLink(for name: String) -> String {
        let plain = name.folding(options: .diacriticInsensitive, locale: nil).lowercased()
            .filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
        return plain.first?.isLetter == true ? plain + "://" : ""
    }
}

@available(iOS 26.5, *)
struct OpeningPauseConfig: Codable, Equatable {
    static let defaultMessage = "What's your intention?"

    /// The pause covers whatever is chosen here, so there is no separate switch.
    /// includeEntireCategory: picking a whole category gives us its apps too.
    var selection = FamilyActivitySelection(includeEntireCategory: true)
    var seconds = 10
    var message = ""
    /// How long an app is allowed after the pause, or `tomorrow`.
    var pauseAgainMinutes = 10
    var returnApps: [ApplicationToken: ReturnApp] = [:]

    /// The most apps iOS can shield in one store.
    static let maxApps = 50
    /// Pauses again after midnight.
    static let tomorrow = 0

    static func minutesText(_ minutes: Int) -> String { minutes == 1 ? "1 minute" : "\(minutes) minutes" }

    func openUntil(from now: Date) -> Date {
        guard pauseAgainMinutes == Self.tomorrow else { return now.addingTimeInterval(TimeInterval(pauseAgainMinutes * 60)) }
        let calendar = Calendar.current
        return calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)) ?? now
    }

    var displayMessage: String {
        let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? Self.defaultMessage : trimmed
    }
}

@available(iOS 26.5, *)
enum OpeningPauseStore {
    private struct Request: Codable {
        let token: ApplicationToken
        let date: Date
    }

    private enum Key {
        static let config = "openingPause.config"
        static let open = "openingPause.open"
        static let request = "openingPause.request"
    }

    private static let defaults = UserDefaults(suiteName: appGroupID)!
    private static let settings = ManagedSettingsStore(named: .init("openingPause"))
    static let reshield = DeviceActivityName("openingPause.reshield")
    /// A tap on the shield opens the app at once. Anything older is a leftover.
    private static let requestLifetime: TimeInterval = 60

    // MARK: Settings

    static var config: OpeningPauseConfig {
        get { read(OpeningPauseConfig.self, Key.config) ?? OpeningPauseConfig() }
        set { write(newValue, Key.config) }
    }

    // MARK: Shield button -> breathing screen

    /// Whether this app is held back by a pause right now. A block has its own
    /// store, so it stays on whatever happens here.
    static func isPausing(_ token: ApplicationToken) -> Bool {
        config.selection.applicationTokens.contains(token) && openApps()[token] == nil
    }

    static func requestBreath(for token: ApplicationToken) {
        write(Request(token: token, date: Date()), Key.request)
    }

    /// Returns the app someone just tried to open, once.
    static func takeRequest() -> ApplicationToken? {
        defer { defaults.removeObject(forKey: Key.request) }
        guard let request = read(Request.self, Key.request),
              Date().timeIntervalSince(request.date) < requestLifetime else { return nil }
        return request.token
    }

    // MARK: Open apps

    /// Lifts the shield from one app for as long as the settings say.
    static func open(_ token: ApplicationToken) {
        let config = config
        var open = openApps()
        let end = config.openUntil(from: Date())
        if config.selection.applicationTokens.contains(token) {
            open[token] = end
        } else {
            // iOS can hand the shield a token that differs from the saved one.
            // Open every app then, so nobody waits and stays locked out.
            for known in config.selection.applicationTokens { open[known] = end }
        }
        write(open, Key.open)
        reconcile()
    }

    /// Makes the shields match the settings and the apps still open, and
    /// schedules the next time a shield has to come back.
    static func reconcile() {
        let config = config
        let open = openApps()
        write(open, Key.open)

        let shielded = config.selection.applicationTokens.subtracting(open.keys)
        // Over its limit, iOS shields nothing at all. The settings say so too.
        settings.shield.applications = shielded.isEmpty ? nil : Set(shielded.prefix(OpeningPauseConfig.maxApps))

        let center = DeviceActivityCenter()
        guard !config.selection.applicationTokens.isEmpty, let next = open.values.min() else {
            center.stopMonitoring([reshield])
            return
        }
        // The monitor runs when the interval starts. iOS refuses intervals under
        // 15 minutes, so the end is far away and only the start matters. It also
        // gives a phone that is asleep at that moment time to catch up.
        let units: Set<Calendar.Component> = [.year, .month, .day, .hour, .minute, .second]
        let calendar = Calendar.current
        let schedule = DeviceActivitySchedule(
            intervalStart: calendar.dateComponents(units, from: next),
            intervalEnd: calendar.dateComponents(units, from: next.addingTimeInterval(12 * 60 * 60)),
            repeats: false
        )
        // If iOS refuses, the app stays open until Blocker is next opened. That is
        // the lesser harm: a pause should never turn into a block.
        try? center.startMonitoring(reshield, during: schedule)
    }

    private static func openApps() -> [ApplicationToken: Date] {
        // The monitor may run a moment early; that app counts as closed.
        let cutoff = Date().addingTimeInterval(5)
        return (read([ApplicationToken: Date].self, Key.open) ?? [:]).filter { $0.value > cutoff }
    }

    // MARK: Storage

    private static func read<T: Decodable>(_ type: T.Type, _ key: String) -> T? {
        defaults.data(forKey: key).flatMap { try? PropertyListDecoder().decode(type, from: $0) }
    }

    private static func write<T: Encodable>(_ value: T, _ key: String) {
        guard let data = try? PropertyListEncoder().encode(value) else { return }
        defaults.set(data, forKey: key)
    }
}
