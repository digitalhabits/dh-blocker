import SwiftRs
import Tauri
import UIKit
import SwiftUI
import FamilyControls
import ManagedSettings
import DeviceActivity
import UserNotifications
import WebKit
import os

/// NSLog redacts its `%@` arguments to "<private>" and only reaches Console while
/// something is attached to the process, so a standalone build — every build after
/// a reboot — logged nothing usable. Log through Logger with public values instead.
private let scheduleLog = Logger(subsystem: "com.reddblock.app", category: "schedule")

private func logSchedule(_ message: String) {
    scheduleLog.notice("[ReDD Schedule] \(message, privacy: .public)")
}

private let scheduleRecheckEvent = DeviceActivityEvent.Name("redd-recheck")

extension ScheduleWindowSignature {
    init(_ schedule: DeviceActivitySchedule) {
        self.init(
            intervalStart: schedule.intervalStart,
            intervalEnd: schedule.intervalEnd,
            repeats: schedule.repeats,
            warningTime: schedule.warningTime
        )
    }
}

// MARK: - Argument Types

class AuthorizationArgs: Decodable {}

class BlockWebsitesArgs: Decodable {
    let domains: [String]
}

class UnblockWebsitesArgs: Decodable {}

class BlockAppsForTokensArgs: Decodable {
    let tokenData: [String]  // Base64-encoded ApplicationToken data
}

class UnblockAppsArgs: Decodable {}

class RefreshActivityTokensArgs: Decodable {
    let applicationTokenData: [String]
    let categoryTokenData: [String]
}

class StartBlockArgs: Decodable {
    let isManualStop: Bool?
    /// Legacy field: domains to BLOCK (blocklist semantics). Kept for back-compat.
    let domains: [String]
    let appTokenData: [String]?
    let categoryTokenData: [String]?
    let blocklistEmoji: String?
    let blocklistName: String?
    let blocklistColorHex: String?
    let blockStartMs: Double?
    let blockEndMs: Double?
    /// Manual blocked and allowed unions can overlap. Swift resolves precedence.
    /// Optional so older payloads decode unchanged.
    let mode: String?
    let blockedDomains: [String]?
    let allowedDomains: [String]?
    let blockedAppTokenData: [String]?
    let allowedAppTokenData: [String]?
    /// Shield-attribution display fields for the earliest-started active
    /// allow-mode block (the per-target display fields above describe the
    /// overall display winner, which may be a blocklist block).
    let allowlistBlocklistEmoji: String?
    let allowlistBlocklistName: String?
    let allowlistBlocklistColorHex: String?
    let allowlistBlockStartMs: Double?
    let allowlistBlockEndMs: Double?
    /// When present, cancel every manual restart not listed here.
    let pausedBlockIds: [String]?
}

class ClearBlockArgs: Decodable {
    let pausedBlockIds: [String]?
}

class ScheduleBlockArgs: Decodable {
    let id: String?
    let startHour: Int
    let startMinute: Int
    let endHour: Int
    let endMinute: Int
    let domains: [String]?
    let appTokenData: [String]?  // Base64-encoded ApplicationToken data
    let categoryTokenData: [String]?  // Base64-encoded ActivityCategoryToken data
}

class UnscheduleBlockArgs: Decodable {
    let id: String?  // If nil, unschedule all
}

class ScheduleEntry: Decodable {
    let id: String
    let startHour: Int
    let startMinute: Int
    let endHour: Int
    let endMinute: Int
    let domains: [String]?
    let appTokenData: [String]?
    let categoryTokenData: [String]?
    /// Optional weekday filter: Mon=0 … Sun=6
    let days: [Int]?
    /// Whether DeviceActivity should repeat this schedule entry.
    let repeats: Bool?
    /// Optional active window start/end (epoch milliseconds). Extension uses this
    /// to enforce non-repeating and date-limited schedule semantics.
    let activeFromTimestampMs: Double?
    let activeUntilTimestampMs: Double?
    /// Optional pause state propagated from the JS schedule model.
    let isPaused: Bool?
    let pauseEndTimestampMs: Double?
    /// Blocklist presentation for shield snapshot (optional).
    let blocklistEmoji: String?
    let blocklistName: String?
    let blocklistColorHex: String?
    /// "allowlist" when this entry's domains/tokens are ALLOWED items;
    /// nil/"blocklist" = blocked items (legacy semantics).
    let mode: String?
    /// Focus space id, for start warnings.
    let blocklistId: String?
}

class CancelResumeArgs: Decodable {
    let blockId: String
    let isSchedule: Bool
}

class SetSchedulesArgs: Decodable {
    let schedules: [ScheduleEntry]
}

class ShowActivityPickerArgs: Decodable {
    let initialApplicationTokenData: [String]?
    let initialCategoryTokenData: [String]?
    /// "allowlist" when picking for an allow-mode focus space. Allow-mode
    /// enforcement (`.all(except:)`) only accepts individual app tokens, so
    /// the picker then expands category picks into their member apps
    /// (`includeEntireCategory`) and drops the category tokens themselves.
    let mode: String?
}

// One-off DeviceActivity (pause resume / block end)
class RegisterOneOffActivityArgs: Decodable {
    let activityName: String
    let startTimestampMs: Double
}

class SetResumePayloadArgs: Decodable {
    let blockId: String
    let domains: [String]
    let appTokenData: [String]?
    let categoryTokenData: [String]?
    /// "allowlist" when this payload's items are ALLOWED items.
    let mode: String?
}

class SetBlockEndStateArgs: Decodable {
    let blockId: String
    let domains: [String]
    let appTokenData: [String]?
    let categoryTokenData: [String]?
    /// "allowlist" when this payload's items are ALLOWED items.
    let mode: String?
}

// MARK: - Activity Picker SwiftUI View

@available(iOS 16.0, *)
private enum PickerStep {
    case picker
    case review
}

@available(iOS 16.0, *)
private struct SelectedReviewView: View {
    let selection: FamilyActivitySelection
    let onDone: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Selected")
                    .font(.headline)

                let totalApps = selection.applicationTokens.count
                let totalCats = selection.categoryTokens.count
                let totalWebs = selection.webDomainTokens.count

                if totalApps == 0 && totalCats == 0 && totalWebs == 0 {
                    Text("No items selected")
                        .font(.caption)
                        .foregroundColor(.secondary)
                } else {
                    Text(summaryText(apps: totalApps, categories: totalCats, domains: totalWebs))
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
            }
            .padding(.horizontal)
            .padding(.vertical, 10)

            Divider()

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if !selection.categoryTokens.isEmpty {
                        Text("Categories")
                            .font(.caption2)
                            .fontWeight(.semibold)
                            .foregroundColor(.secondary)
                            .textCase(.uppercase)
                            .padding(.horizontal)
                            .padding(.top, 8)

                        ForEach(Array(selection.categoryTokens), id: \.self) { token in
                            Label(token)
                                .labelStyle(.titleAndIcon)
                                .font(.subheadline)
                                .padding(.horizontal)
                                .padding(.vertical, 6)
                        }
                    }

                    if !selection.applicationTokens.isEmpty {
                        Text("Apps")
                            .font(.caption2)
                            .fontWeight(.semibold)
                            .foregroundColor(.secondary)
                            .textCase(.uppercase)
                            .padding(.horizontal)
                            .padding(.top, 8)

                        ForEach(Array(selection.applicationTokens), id: \.self) { token in
                            Label(token)
                                .labelStyle(.titleAndIcon)
                                .font(.subheadline)
                                .padding(.horizontal)
                                .padding(.vertical, 6)
                        }
                    }

                    if !selection.webDomainTokens.isEmpty {
                        Text("Websites")
                            .font(.caption2)
                            .fontWeight(.semibold)
                            .foregroundColor(.secondary)
                            .textCase(.uppercase)
                            .padding(.horizontal)
                            .padding(.top, 8)

                        ForEach(Array(selection.webDomainTokens), id: \.self) { token in
                            Label(token)
                                .labelStyle(.titleAndIcon)
                                .font(.subheadline)
                                .padding(.horizontal)
                                .padding(.vertical, 6)
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(.systemGroupedBackground))
    }

    private func summaryText(apps: Int, categories: Int, domains: Int) -> String {
        var parts: [String] = []
        if apps > 0 { parts.append("\(apps) app\(apps > 1 ? "s" : "")") }
        if categories > 0 { parts.append("\(categories) categor\(categories > 1 ? "ies" : "y")") }
        if domains > 0 { parts.append("\(domains) domain\(domains > 1 ? "s" : "")") }
        return parts.joined(separator: ", ")
    }
}

@available(iOS 16.0, *)
struct ActivityPickerView: View {
    @State private var selection: FamilyActivitySelection
    @State private var step: PickerStep = .picker
    let initialSelection: FamilyActivitySelection
    let isAllowMode: Bool

    init(initialSelection: FamilyActivitySelection = FamilyActivitySelection(), isAllowMode: Bool = false, onDone: @escaping (FamilyActivitySelection) -> Void, onCancel: @escaping () -> Void) {
        self._selection = State(initialValue: initialSelection)
        self.initialSelection = initialSelection
        self.isAllowMode = isAllowMode
        self.onDone = onDone
        self.onCancel = onCancel
    }
    private let onDone: (FamilyActivitySelection) -> Void
    private let onCancel: () -> Void

    var body: some View {
        NavigationStack {
            Group {
                if step == .picker {
                    VStack(spacing: 0) {
                        if isAllowMode {
                            Text("Selecting a category allows the apps currently in it — each app is added individually.")
                                .font(.footnote)
                                .foregroundColor(.secondary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal)
                                .padding(.vertical, 8)
                        }
                        FamilyActivityPicker(selection: $selection)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                } else {
                    SelectedReviewView(selection: selection, onDone: { onDone(selection) })
                }
            }
            .navigationTitle(step == .picker ? "Select Apps" : "Selected")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if step == .picker {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") {
                            onCancel()
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Next") {
                            step = .review
                        }
                    }
                } else {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Back") {
                            step = .picker
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") {
                            onDone(selection)
                        }
                    }
                }
            }
        }
    }
}

/// iPad: the inline picker has no search field on iPadOS 26 (Apple FB22855662); Apple's own sheet keeps it.
@available(iOS 16.0, *)
struct SystemActivityPickerHost: View {
    @State private var selection: FamilyActivitySelection
    @State private var pickerShown = false
    let onDone: (FamilyActivitySelection) -> Void

    init(initialSelection: FamilyActivitySelection, onDone: @escaping (FamilyActivitySelection) -> Void) {
        self._selection = State(initialValue: initialSelection)
        self.onDone = onDone
    }

    var body: some View {
        Color.clear
            .modifier(SystemPickerSheet(isPresented: $pickerShown, selection: $selection))
            .onAppear { pickerShown = true }
            .onChange(of: pickerShown) { shown in if !shown { onDone(selection) } }
    }
}

/// Apple's picker sheet, titled "Select Apps" where the OS allows it.
@available(iOS 16.0, *)
private struct SystemPickerSheet: ViewModifier {
    @Binding var isPresented: Bool
    @Binding var selection: FamilyActivitySelection

    func body(content: Content) -> some View {
        if #available(iOS 26.2, *) {
            content.familyActivityPicker(title: "Select Apps", headerText: nil, footerText: nil, isPresented: $isPresented, selection: $selection)
        } else {
            content.familyActivityPicker(isPresented: $isPresented, selection: $selection)
        }
    }
}

// MARK: - Screen Time Plugin

@available(iOS 16.0, *)
class ScreentimePlugin: Plugin {
    
    private let store = ManagedSettingsStore()
    private let center = DeviceActivityCenter()

    override func load(webview: WKWebView) {
        UNUserNotificationCenter.current().delegate = StartWarningPresenter.shared
    }
    
    // Persist the current selection to the App Group's UserDefaults so it survives
    // app restarts AND is accessible to the DeviceActivityMonitor extension.
    // ManagedSettingsStore persists blocks at the OS level, but we need the selection
    // to re-apply blocks and show the picker state.
    private static let selectionKey = "redd.activitySelection"
    private static let authorizationApprovedKey = "redd.authorizationApproved"
    
    private static var sharedDefaults: UserDefaults? {
        return UserDefaults(suiteName: appGroupID)
    }
    
    private static var currentSelection: FamilyActivitySelection {
        get {
            if let data = sharedDefaults?.data(forKey: selectionKey),
               let selection = try? JSONDecoder().decode(FamilyActivitySelection.self, from: data) {
                return selection
            }
            return FamilyActivitySelection()
        }
        set {
            if let data = try? JSONEncoder().encode(newValue) {
                sharedDefaults?.set(data, forKey: selectionKey)
            }
        }
    }

    /// A .notDetermined reading is ambiguous when we have seen an approval
    /// before: the authorization center may still be resolving moments after
    /// launch, or the user may have revoked access in Settings. checkAuthorization
    /// waits this long for it to resolve before concluding it is revoked.
    private static let authorizationSettleAttempts = 10
    private static let authorizationSettleIntervalNs: UInt64 = 150_000_000

    private static var hasCachedAuthorizationApproval: Bool {
        get {
            sharedDefaults?.bool(forKey: authorizationApprovedKey) ?? false
        }
        set {
            sharedDefaults?.set(newValue, forKey: authorizationApprovedKey)
        }
    }
    
    // MARK: - Authorization

    /// FamilyControls reports `authorizationStatus` as `.notDetermined` on a fresh
    /// app launch even when the OS-level grant is still active. Persist the last
    /// known approved state so onboarding and native commands stay in sync across launches.
    /// The centre's own answer, with no cached approval standing in for it.
    private func rawAuthorizationStatus() -> AuthorizationStatus {
        let read = { AuthorizationCenter.shared.authorizationStatus }
        return Thread.isMainThread ? read() : DispatchQueue.main.sync(execute: read)
    }

    private func resolvedAuthorizationStatus() -> AuthorizationStatus {
        let status = rawAuthorizationStatus()
        switch status {
        case .approved, .approvedWithDataAccess:
            Self.hasCachedAuthorizationApproval = true
        case .denied:
            Self.hasCachedAuthorizationApproval = false
        case .notDetermined:
            // Stands in for a status that is probably still resolving, so a
            // launch does not flap to "not authorised". checkAuthorization is
            // what clears the cache once it has waited and seen the reading
            // stay .notDetermined — the revoked case.
            return Self.hasCachedAuthorizationApproval ? .approved : status
        @unknown default:
            break
        }
        return status
    }
    
    @objc public func requestAuthorization(_ invoke: Invoke) throws {
        Task { @MainActor in
            do {
                try await AuthorizationCenter.shared.requestAuthorization(for: .individual)
                let status = self.resolvedAuthorizationStatus()
                invoke.resolve([
                    "granted": self.authorizationIsApproved(status),
                    "status": self.statusString(status)
                ])
            } catch {
                // iOS can occasionally report a cancellation error even though the
                // authorization state has already switched to approved.
                let status = self.resolvedAuthorizationStatus()
                if self.authorizationIsApproved(status) {
                    invoke.resolve([
                        "granted": true,
                        "status": self.statusString(status)
                    ])
                    return
                }
                invoke.resolve([
                    "granted": false,
                    "status": "error",
                    "error": error.localizedDescription
                ])
            }
        }
    }
    
    @objc public func checkAuthorization(_ invoke: Invoke) throws {
        // A revoked approval and a still-resolving one both read .notDetermined,
        // and the app asks this during startup, so elapsed time cannot tell them
        // apart. Wait for the reading to settle instead: if it never resolves,
        // the approval is gone and the cache must stop claiming otherwise, or
        // the app goes on showing focus spaces as on while nothing is shielded.
        Task {
            if Self.hasCachedAuthorizationApproval, self.rawAuthorizationStatus() == .notDetermined {
                var settled = false
                for _ in 0..<Self.authorizationSettleAttempts {
                    try? await Task.sleep(nanoseconds: Self.authorizationSettleIntervalNs)
                    if self.rawAuthorizationStatus() != .notDetermined {
                        settled = true
                        break
                    }
                }
                if !settled { Self.hasCachedAuthorizationApproval = false }
            }
            let status = self.resolvedAuthorizationStatus()
            invoke.resolve([
                "granted": self.authorizationIsApproved(status),
                "status": self.statusString(status)
            ])
        }
    }
    
    // MARK: - Activity Picker
    
    @objc public func showActivityPicker(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ShowActivityPickerArgs.self)
        Task { @MainActor in
            guard let windowScene = UIApplication.shared.connectedScenes.first as? UIWindowScene,
                  let rootVC = windowScene.windows.first?.rootViewController else {
                invoke.resolve([
                    "cancelled": true,
                    "error": "No root view controller found"
                ])
                return
            }
            
            // Find the topmost presented view controller
            var topVC = rootVC
            while let presented = topVC.presentedViewController {
                topVC = presented
            }

            let isAllowMode = args.mode == "allowlist"
            let hasExplicitInitialSelection =
                args.initialApplicationTokenData != nil || args.initialCategoryTokenData != nil
            let initialSelection = decodeSelection(
                applicationTokenData: args.initialApplicationTokenData,
                categoryTokenData: args.initialCategoryTokenData,
                includeEntireCategory: isAllowMode
            ) ?? (hasExplicitInitialSelection ? FamilyActivitySelection(includeEntireCategory: isAllowMode) : ScreentimePlugin.currentSelection)

            let finish: (FamilyActivitySelection) -> Void = { selection in
                    // Store the selection
                    ScreentimePlugin.currentSelection = selection

                    // Allow mode: `includeEntireCategory` expanded category picks
                    // into member app tokens, which are the only thing
                    // `.all(except:)` can enforce — drop the category tokens.
                    let encodedAppTokens = self.encodeApplicationTokens(selection.applicationTokens)
                    let encodedCategoryTokens = isAllowMode ? [] : self.encodeCategoryTokens(selection.categoryTokens)

                    // Dismiss the picker
                    topVC.dismiss(animated: true) {
                        var response: [String: Any] = [
                            "cancelled": false,
                            "applicationTokens": encodedAppTokens,
                            "categoryTokens": encodedCategoryTokens,
                            "applicationCount": selection.applicationTokens.count,
                            "categoryCount": isAllowMode ? 0 : selection.categoryTokens.count
                        ]
                        invoke.resolve(response)
                    }
                }
            let cancel = {
                topVC.dismiss(animated: true) {
                    invoke.resolve([
                        "cancelled": true,
                        "applicationCount": 0,
                        "categoryCount": 0
                    ])
                }
            }
            if UIDevice.current.userInterfaceIdiom == .pad {
                let host = UIHostingController(rootView: SystemActivityPickerHost(initialSelection: initialSelection, onDone: finish))
                host.modalPresentationStyle = .overFullScreen
                host.view.backgroundColor = .clear
                topVC.present(host, animated: false)
                return
            }
            let pickerView = ActivityPickerView(initialSelection: initialSelection, isAllowMode: isAllowMode, onDone: finish, onCancel: cancel)
            
            let hostingController = UIHostingController(rootView: pickerView)
            hostingController.modalPresentationStyle = .pageSheet
            topVC.present(hostingController, animated: true)
        }
    }
    
    // MARK: - Website Blocking

    private func encodeApplicationTokens(_ tokens: Set<ApplicationToken>) -> [String] {
        tokens.compactMap { token in
            guard let data = try? JSONEncoder().encode(token) else {
                return nil
            }
            return data.base64EncodedString()
        }
    }

    private func encodeCategoryTokens(_ tokens: Set<ActivityCategoryToken>) -> [String] {
        tokens.compactMap { token in
            guard let data = try? JSONEncoder().encode(token) else {
                return nil
            }
            return data.base64EncodedString()
        }
    }

    private func decodeApplicationTokenArray(_ tokenData: [String]) -> [ApplicationToken]? {
        var tokens: [ApplicationToken] = []
        for tokenString in tokenData {
            guard let data = Data(base64Encoded: tokenString),
                  let token = try? JSONDecoder().decode(ApplicationToken.self, from: data) else {
                return nil
            }
            tokens.append(token)
        }
        return tokens
    }

    private func decodeCategoryTokenArray(_ tokenData: [String]) -> [ActivityCategoryToken]? {
        var tokens: [ActivityCategoryToken] = []
        for tokenString in tokenData {
            guard let data = Data(base64Encoded: tokenString),
                  let token = try? JSONDecoder().decode(ActivityCategoryToken.self, from: data) else {
                return nil
            }
            tokens.append(token)
        }
        return tokens
    }

    private func encodeTokenArray<T: Encodable>(_ tokens: [T]) -> [String]? {
        var encoded: [String] = []
        for token in tokens {
            guard let data = try? JSONEncoder().encode(token) else {
                return nil
            }
            encoded.append(data.base64EncodedString())
        }
        return encoded
    }

    private func decodeApplicationTokens(_ tokenData: [String]?) -> Set<ApplicationToken> {
        var tokens = Set<ApplicationToken>()
        for tokenString in tokenData ?? [] {
            if let data = Data(base64Encoded: tokenString),
               let token = try? JSONDecoder().decode(ApplicationToken.self, from: data) {
                tokens.insert(token)
            }
        }
        return tokens
    }

    private func decodeCategoryTokens(_ tokenData: [String]?) -> Set<ActivityCategoryToken> {
        var tokens = Set<ActivityCategoryToken>()
        for tokenString in tokenData ?? [] {
            if let data = Data(base64Encoded: tokenString),
               let token = try? JSONDecoder().decode(ActivityCategoryToken.self, from: data) {
                tokens.insert(token)
            }
        }
        return tokens
    }

    private func decodeSelection(
        applicationTokenData: [String]?,
        categoryTokenData: [String]?,
        includeEntireCategory: Bool = false
    ) -> FamilyActivitySelection? {
        let appTokens = decodeApplicationTokens(applicationTokenData)
        let categoryTokens = decodeCategoryTokens(categoryTokenData)

        guard !appTokens.isEmpty || !categoryTokens.isEmpty else {
            return nil
        }

        var selection = FamilyActivitySelection(includeEntireCategory: includeEntireCategory)
        selection.applicationTokens = appTokens
        selection.categoryTokens = categoryTokens
        return selection
    }

    // MARK: - Shield UI snapshot (default / manual ManagedSettingsStore)

    /// Updates App Group `ShieldUISnapshot.manual` after the default store changes. Pass `nil` for an
    /// axis to leave that axis’s prior snapshot entries unchanged (e.g. `blockApps` does not clear domains).
    /// `replaceAllowlistFallback: true` overwrites the manual allowlist fallback with `allowlistFallback`
    /// (including clearing it with nil); false preserves the prior value (legacy single-axis callers).
    private func persistManualShieldSnapshot(
        replaceDomains: [String]?,
        replaceAppTokens: [String]?,
        replaceCategoryTokens: [String]?,
        blocklistEmoji: String? = nil,
        blocklistName: String? = nil,
        blocklistColorHex: String? = nil,
        blockStartMs: Double? = nil,
        blockEndMs: Double? = nil,
        replaceAllowlistFallback: Bool = false,
        allowlistFallback: ShieldAttribution? = nil
    ) {
        let previous = SharedShieldSnapshotStore.load()
        let scheduleSection = previous?.schedule
        var domainMap = previous?.manual?.domainByNormalizedHost ?? [:]
        var appMap = previous?.manual?.appByTokenData ?? [:]
        var categoryMap = previous?.manual?.categoryByTokenData ?? [:]
        let fallback = replaceAllowlistFallback ? allowlistFallback : previous?.manual?.allowlistFallback

        let nowMs = Date().timeIntervalSince1970 * 1000
        let startedMs = blockStartMs ?? nowMs
        let row = ShieldAttribution(
            sourceId: "manual",
            enforcementStartedAtMs: startedMs,
            blocklistEmoji: blocklistEmoji,
            blocklistName: blocklistName,
            blocklistColorHex: blocklistColorHex,
            blockStartedAtMs: startedMs,
            blockEndsAtMs: blockEndMs
        )

        if let hosts = replaceDomains {
            domainMap = [:]
            for raw in hosts {
                let key = ShieldSnapshotNormalization.normalizedWebHost(raw)
                domainMap[key] = row
            }
        }
        if let appTokens = replaceAppTokens {
            appMap = [:]
            for t in appTokens {
                appMap[t] = row
            }
        }
        if let categoryTokens = replaceCategoryTokens {
            categoryMap = [:]
            for t in categoryTokens {
                categoryMap[t] = row
            }
        }

        let manualSection: ShieldAttributionSection?
        if domainMap.isEmpty && appMap.isEmpty && categoryMap.isEmpty && fallback == nil {
            manualSection = nil
        } else {
            manualSection = ShieldAttributionSection(
                domainByNormalizedHost: domainMap,
                appByTokenData: appMap,
                categoryByTokenData: categoryMap,
                allowlistFallback: fallback
            )
        }

        let snapshot = ShieldUISnapshot(
            schemaVersion: ShieldUISnapshot.currentSchemaVersion,
            updatedAtMs: nowMs,
            manual: manualSection,
            schedule: scheduleSection
        )
        SharedShieldSnapshotStore.save(snapshot)
    }
    
    /// Check if Screen Time authorization is granted
    private func isAuthorized() -> Bool {
        return authorizationIsApproved(resolvedAuthorizationStatus())
    }

    private func authorizationIsApproved(_ status: AuthorizationStatus) -> Bool {
        switch status {
        case .approved, .approvedWithDataAccess:
            return true
        case .notDetermined, .denied:
            return false
        @unknown default:
            return false
        }
    }
    
    @objc public func blockWebsites(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(BlockWebsitesArgs.self)
        
        // Convert domain strings to WebDomain objects
        // Screen Time API supports up to 50 domains per store
        let truncated = args.domains.count > 50
        let webDomains = Set(args.domains.prefix(50).map { WebDomain(domain: $0) })
        
        store.webContent.blockedByFilter = .specific(webDomains)

        persistManualShieldSnapshot(
            replaceDomains: Array(args.domains.prefix(50)),
            replaceAppTokens: nil,
            replaceCategoryTokens: nil
        )
        
        var response: [String: Any] = [
            "success": true,
            "blockedCount": webDomains.count
        ]
        if truncated {
            response["warning"] = "Only first 50 of \(args.domains.count) domains blocked (Screen Time API limit)"
        }
        invoke.resolve(response)
    }
    
    @objc public func unblockWebsites(_ invoke: Invoke) throws {
        store.webContent.blockedByFilter = nil
        persistManualShieldSnapshot(replaceDomains: [], replaceAppTokens: nil, replaceCategoryTokens: nil)
        invoke.resolve(["success": true])
    }
    
    // MARK: - App Blocking
    
    @objc public func blockApps(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(BlockAppsForTokensArgs.self)
        
        // Decode ApplicationToken from base64-encoded data
        var tokens = Set<ApplicationToken>()
        var failedDecodes = 0
        for tokenString in args.tokenData {
            if let data = Data(base64Encoded: tokenString) {
                if let token = try? JSONDecoder().decode(ApplicationToken.self, from: data) {
                    tokens.insert(token)
                } else {
                    failedDecodes += 1
                }
            } else {
                failedDecodes += 1
            }
        }
        
        guard !tokens.isEmpty else {
            invoke.resolve([
                "success": false,
                "error": "No valid app tokens provided"
            ])
            return
        }
        
        store.shield.applications = tokens

        persistManualShieldSnapshot(
            replaceDomains: nil,
            replaceAppTokens: args.tokenData,
            replaceCategoryTokens: nil
        )
        
        var response: [String: Any] = [
            "success": true,
            "blockedCount": tokens.count
        ]
        if failedDecodes > 0 {
            response["warning"] = "Failed to decode \(failedDecodes) of \(args.tokenData.count) app token(s)"
        }
        invoke.resolve(response)
    }
    
    @objc public func unblockApps(_ invoke: Invoke) throws {
        store.shield.applications = nil
        persistManualShieldSnapshot(replaceDomains: nil, replaceAppTokens: [], replaceCategoryTokens: nil)
        invoke.resolve(["success": true])
    }

    /// Refresh picker-issued tokens before JS rewrites schedules and manual
    /// block state. The API was introduced in iOS 26.5; older systems keep the
    /// stable token behavior they have always used and report a clean no-op.
    @objc public func refreshActivityTokens(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(RefreshActivityTokensArgs.self)

        guard #available(iOS 26.5, *) else {
            invoke.resolve([
                "success": true,
                "supported": false,
                "applicationTokens": args.applicationTokenData,
                "categoryTokens": args.categoryTokenData,
            ])
            return
        }

        guard isAuthorized() else {
            invoke.resolve([
                "success": false,
                "supported": true,
                "error": "Screen Time authorization not granted",
            ])
            return
        }
        guard var applicationTokens = decodeApplicationTokenArray(args.applicationTokenData),
              var categoryTokens = decodeCategoryTokenArray(args.categoryTokenData) else {
            invoke.resolve([
                "success": false,
                "supported": true,
                "error": "One or more saved Screen Time tokens could not be decoded",
            ])
            return
        }

        do {
            if !applicationTokens.isEmpty {
                try ManagedSettingsStore.refresh(&applicationTokens)
            }
            if !categoryTokens.isEmpty {
                try ManagedSettingsStore.refresh(&categoryTokens)
            }
            guard let encodedApplications = encodeTokenArray(applicationTokens),
                  let encodedCategories = encodeTokenArray(categoryTokens) else {
                invoke.resolve([
                    "success": false,
                    "supported": true,
                    "error": "Refreshed Screen Time tokens could not be encoded",
                ])
                return
            }
            invoke.resolve([
                "success": true,
                "supported": true,
                "applicationTokens": encodedApplications,
                "categoryTokens": encodedCategories,
            ])
        } catch {
            invoke.resolve([
                "success": false,
                "supported": true,
                "error": error.localizedDescription,
            ])
        }
    }
    
    // MARK: - Combined Block (websites + explicit app/category payloads)
    
    @objc public func startBlock(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(StartBlockArgs.self)
        cancelOrphanedManualRestarts(retaining: args.pausedBlockIds)
        
        let allowedDomains = args.allowedDomains ?? []
        let allowedAppTokenData = args.allowedAppTokenData ?? []
        if let error = IOSPolicyResolver.manualLimitError(
            domains: allowedDomains, apps: allowedAppTokenData, isStop: args.isManualStop == true
        ) {
            invoke.resolve(["success": false, "error": error])
            return
        }

        let truncated = args.domains.count > 50
        let webDomains = Set(args.domains.prefix(50).map { WebDomain(domain: $0) })

        let appTokens = decodeApplicationTokens(args.appTokenData)
        let categoryTokens = decodeCategoryTokens(args.categoryTokenData)

        // Persist current manual block state to App Group so extension can merge on resume/block-end.
        // This record holds BLOCKED items only (mode nil); allowed items live in the
        // separate allowlist record so merge/subtract math never mixes semantics.
        let manualState = buildScheduleData(
            domains: args.domains,
            appTokenData: args.appTokenData,
            categoryTokenData: args.categoryTokenData,
            days: nil
        )
        let previousManual = SharedManualBlockStore.loadManualBlockState()
        guard SharedManualBlockStore.saveManualBlockState(manualState) else {
            invoke.resolve(["success": false, "error": "Failed to persist manual block state"])
            return
        }
        if allowedDomains.isEmpty && allowedAppTokenData.isEmpty {
            SharedManualBlockStore.clearManualAllowlistState()
        } else {
            guard SharedManualBlockStore.saveManualAllowlistState(
                buildScheduleData(
                    domains: allowedDomains,
                    appTokenData: allowedAppTokenData,
                    categoryTokenData: nil,
                    days: nil,
                    mode: "allowlist"
                )
            ) else {
                let restored = previousManual ?? buildScheduleData(domains: [], appTokenData: [], categoryTokenData: [])
                if !SharedManualBlockStore.saveManualBlockState(restored) {
                    NSLog("[ReDD Allowlist] Failed to restore previous manual block state")
                }
                invoke.resolve(["success": false, "error": "Failed to persist manual allowlist state"])
                return
            }
        }
        // Web filter and app shields are derived state: recompute both channels
        // from the App Group.
        IOSWebPolicyApplier.reapplyWebPolicy()
        IOSAppPolicyApplier.reapplyAppPolicy()

        // Allowed items get no per-target rows (they are not blocked); the
        // section-level fallback attributes "blocked for not being allowed"
        // shields to the earliest-started active allow-mode block.
        var manualAllowlistFallback: ShieldAttribution? = nil
        if !allowedDomains.isEmpty || !allowedAppTokenData.isEmpty {
            let nowMs = Date().timeIntervalSince1970 * 1000
            manualAllowlistFallback = ShieldAttribution(
                sourceId: "manual",
                enforcementStartedAtMs: args.allowlistBlockStartMs ?? nowMs,
                blocklistEmoji: args.allowlistBlocklistEmoji,
                blocklistName: args.allowlistBlocklistName,
                blocklistColorHex: args.allowlistBlocklistColorHex,
                blockStartedAtMs: args.allowlistBlockStartMs ?? nowMs,
                blockEndsAtMs: args.allowlistBlockEndMs,
                isAllowlistSource: true
            )
        }

        persistManualShieldSnapshot(
            replaceDomains: Array(args.domains.prefix(50)),
            replaceAppTokens: args.appTokenData ?? [],
            replaceCategoryTokens: args.categoryTokenData ?? [],
            blocklistEmoji: args.blocklistEmoji,
            blocklistName: args.blocklistName,
            blocklistColorHex: args.blocklistColorHex,
            blockStartMs: args.blockStartMs,
            blockEndMs: args.blockEndMs,
            replaceAllowlistFallback: true,
            allowlistFallback: manualAllowlistFallback
        )
        
        var response: [String: Any] = [
            "success": true,
            "websitesBlocked": webDomains.count,
            "appsBlocked": appTokens.count,
            "categoriesBlocked": categoryTokens.count
        ]
        if truncated {
            response["warning"] = "Only first 50 of \(args.domains.count) domains blocked (Screen Time API limit)"
        }
        invoke.resolve(response)
    }
    
    /// Clear only the manual channel: the default store, the App Group manual
    /// record the extension re-applies at every schedule boundary, and the
    /// manual half of the shield snapshot. The named "schedule" store is left
    /// alone so a running schedule keeps enforcing.
    @objc public func clearManualBlock(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(ClearBlockArgs.self)
        cancelOrphanedManualRestarts(retaining: args.pausedBlockIds)
        clearManualChannel()
        invoke.resolve(["success": true])
    }

    private func cancelOrphanedManualRestarts(retaining blockIds: [String]?) {
        guard let blockIds else { return }
        let orphaned = SharedManualBlockStore.removeOrphanedResumePayloads(retaining: Set(blockIds))
            .map { DeviceActivityName("redd-block-resume-\($0)") }
        if !orphaned.isEmpty { center.stopMonitoring(orphaned) }
    }

    private func clearManualChannel() {
        store.webContent.blockedByFilter = nil
        store.shield.applications = nil
        store.shield.applicationCategories = nil
        store.clearAllSettings()
        SharedManualBlockStore.saveManualBlockState(ScheduleBlockData(domains: [], appTokenData: [], categoryTokenData: [], days: nil))
        SharedManualBlockStore.clearManualAllowlistState()
        persistManualShieldSnapshot(
            replaceDomains: [],
            replaceAppTokens: [],
            replaceCategoryTokens: [],
            replaceAllowlistFallback: true,
            allowlistFallback: nil
        )
        // The schedule store's allow exceptions include the manual allowlist just
        // cleared; re-derive them, as every other writer does.
        IOSWebPolicyApplier.reapplyWebPolicy()
        IOSAppPolicyApplier.reapplyAppPolicy()
    }

    /// Clear only the named "schedule" store — the OS-level shields the
    /// DeviceActivityMonitor extension applied. The manual channel is left
    /// alone, so a running one-off block keeps enforcing. Used when a schedule
    /// is switched off open-ended: it stays in the data as paused, so
    /// `setSchedules` sees nothing removed and will not clear the store itself.
    @objc public func clearScheduleBlock(_ invoke: Invoke) throws {
        clearScheduleChannel()
        invoke.resolve(["success": true])
    }

    private func clearScheduleChannel() {
        ManagedSettingsStore(named: .init("schedule")).clearAllSettings()
        ShieldScheduleSnapshotWriter.persistScheduleUnion(activeEntries: [])
    }

    @objc public func clearBlock(_ invoke: Invoke) throws {
        // Also runs when the only block is on a timed break, whose restart must
        // survive: cancel restarts only when the caller says which to keep.
        let args = try invoke.parseArgs(ClearBlockArgs.self)
        cancelOrphanedManualRestarts(retaining: args.pausedBlockIds)
        clearManualChannel()

        // Both stores, for a complete "stop everything" action.
        clearScheduleChannel()
        
        // Note: We intentionally do NOT clear currentSelection here.
        // The selection should persist so the user doesn't have to re-pick
        // apps for the next block cycle. This matches desktop behavior where
        // blocklists persist across block cycles.
        
        invoke.resolve(["success": true])
    }
    
    // MARK: - Scheduling
    
    @objc public func scheduleBlock(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(ScheduleBlockArgs.self)
        let scheduleId = args.id ?? "default"
        
        let scheduleData = buildScheduleData(
            domains: args.domains,
            appTokenData: args.appTokenData,
            categoryTokenData: args.categoryTokenData,
            startHour: args.startHour,
            startMinute: args.startMinute,
            endHour: args.endHour,
            endMinute: args.endMinute
        )
        guard SharedScheduleStore.save(id: scheduleId, data: scheduleData) else {
            invoke.resolve(["success": false, "error": "Failed to persist schedule data"])
            return
        }
        
        let schedule = buildDeviceActivitySchedule(
            startHour: args.startHour,
            startMinute: args.startMinute,
            endHour: args.endHour,
            endMinute: args.endMinute,
            repeats: true
        )
        
        let activityName = DeviceActivityName("redd-block-\(scheduleId)")
        
        do {
            try center.startMonitoring(activityName, during: schedule)
            invoke.resolve(["success": true, "scheduleId": scheduleId])
        } catch {
            invoke.resolve([
                "success": false,
                "error": error.localizedDescription
            ])
        }
    }
    
    /// Set multiple schedules at once (mirrors desktop set-schedules command).
    /// Replaces all existing schedules with the provided list.
    @objc public func setSchedules(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(SetSchedulesArgs.self)
        logSchedule("setSchedules called with \(args.schedules.count) entries")
        // Logged before this call re-registers anything: on the first launch after
        // a restart this is what the system still holds, so an empty list means
        // the reboot dropped our monitors and no interval could have fired.
        let heldActivities = center.activities.map { $0.rawValue }
        logSchedule(
            "activities held before re-registering count=\(heldActivities.count)"
            + " names=\(heldActivities.joined(separator: ","))"
        )
        
        // Get current schedule IDs to determine which to remove
        let existingIds = Set(SharedScheduleStore.loadAll().keys)
        let newIds = Set(args.schedules.map { $0.id })
        
        // Remove schedules that are no longer in the list
        let removedIds = existingIds.subtracting(newIds)
        for id in removedIds {
            center.stopMonitoring([DeviceActivityName("redd-block-\(id)")])
            if id == "default" {
                center.stopMonitoring([DeviceActivityName("redd-block-schedule")])
            }
            SharedScheduleStore.remove(id: id)
        }
        
        // If any schedules were removed, clear the named "schedule" ManagedSettingsStore.
        // The DeviceActivityMonitor extension writes blocks to this store when intervalDidStart
        // fires — those blocks persist at the OS level even after monitoring stops.
        // Remaining active schedules will re-apply their blocks when the system re-fires
        // intervalDidStart for their re-registered monitoring.
        if !removedIds.isEmpty {
            let scheduleStore = ManagedSettingsStore(named: .init("schedule"))
            scheduleStore.clearAllSettings()
        }
        
        // Add/update schedules
        var errors: [String] = []
        var failedSaveIds: [String] = []
        let now = Calendar.current.dateComponents([.hour, .minute], from: Date())
        let nowMinuteOfDay = (now.hour ?? 0) * 60 + (now.minute ?? 0)
        for entry in args.schedules {
            logSchedule(
                "registering id=\(entry.id)"
                + String(format: " start=%02d:%02d end=%02d:%02d", entry.startHour, entry.startMinute, entry.endHour, entry.endMinute)
                + " repeats=\(entry.repeats ?? true)"
                + " from=\(entry.activeFromTimestampMs.map { String($0) } ?? "nil")"
                + " until=\(entry.activeUntilTimestampMs.map { String($0) } ?? "nil")"
                + " paused=\(entry.isPaused ?? false)"
                + " pauseEnd=\(entry.pauseEndTimestampMs.map { String($0) } ?? "nil")"
                + " days=\(entry.days ?? []) domains=\(entry.domains?.count ?? 0)"
            )
            let scheduleData = buildScheduleData(
                domains: entry.domains,
                appTokenData: entry.appTokenData,
                categoryTokenData: entry.categoryTokenData,
                days: entry.days,
                startHour: entry.startHour,
                startMinute: entry.startMinute,
                endHour: entry.endHour,
                endMinute: entry.endMinute,
                activeFromTimestampMs: entry.activeFromTimestampMs,
                activeUntilTimestampMs: entry.activeUntilTimestampMs,
                isPaused: entry.isPaused,
                pauseEndTimestampMs: entry.pauseEndTimestampMs,
                blocklistEmoji: entry.blocklistEmoji,
                blocklistName: entry.blocklistName,
                blocklistColorHex: entry.blocklistColorHex,
                mode: entry.mode,
                blocklistId: entry.blocklistId
            )
            guard SharedScheduleStore.save(id: entry.id, data: scheduleData) else {
                errors.append("Schedule \(entry.id): failed to persist schedule data")
                failedSaveIds.append(entry.id)
                continue
            }
            
            let schedule = buildDeviceActivitySchedule(
                startHour: entry.startHour,
                startMinute: entry.startMinute,
                endHour: entry.endHour,
                endMinute: entry.endMinute,
                repeats: entry.repeats ?? true
            )
            
            let activityName = DeviceActivityName("redd-block-\(entry.id)")

            // setSchedules runs on every launch; replacing a registration just before
            // its start loses that start, so an unchanged one about to start is kept.
            if leaveRegistrationAlone(
                held: center.schedule(for: activityName).map(ScheduleWindowSignature.init),
                desired: ScheduleWindowSignature(schedule),
                nowMinuteOfDay: nowMinuteOfDay
            ) {
                logSchedule("startMonitoring skipped for \(entry.id): unchanged and starting within \(registrationQuietMinutes) min")
                continue
            }

            do {
                try startScheduleMonitoring(activityName, during: schedule, watching: scheduleData)
                logSchedule("startMonitoring succeeded for \(entry.id)")
            } catch {
                logSchedule("startMonitoring failed for \(entry.id): \(error.localizedDescription)")
                errors.append("Schedule \(entry.id): \(error.localizedDescription)")
            }
        }
        
        reapplyActiveScheduleBlocksToStore(entries: args.schedules)
        
        if errors.isEmpty {
            invoke.resolve([
                "success": true,
                "scheduledCount": args.schedules.count
            ])
        } else {
            // Per-entry save failures let a timed stop tell its own lost pause from
            // another space's failure; registration failures do not affect a pause.
            invoke.resolve([
                "success": false,
                "error": errors.joined(separator: "; "),
                "failedSaveIds": failedSaveIds
            ])
        }
    }
    
    /// Adds a one-minute usage event so a start iOS never delivers is recovered by
    /// use. Block mode watches the blocked apps; allow mode names none, meant to count
    /// all use (logged, as that reading is undocumented). Falls back to no event.
    private func startScheduleMonitoring(
        _ name: DeviceActivityName,
        during schedule: DeviceActivitySchedule,
        watching scheduleData: ScheduleBlockData
    ) throws {
        let watchBlocked = !scheduleData.isAllowlist
        let recheck = DeviceActivityEvent(
            applications: watchBlocked ? decodeApplicationTokens(scheduleData.appTokenData) : [],
            categories: watchBlocked ? decodeCategoryTokens(scheduleData.categoryTokenData) : [],
            threshold: DateComponents(minute: 1)
        )
        do {
            try center.startMonitoring(name, during: schedule, events: [scheduleRecheckEvent: recheck])
            logSchedule(
                "recheck event registered for \(name.rawValue) apps=\(recheck.applications.count)"
                + " categories=\(recheck.categories.count) includesAllActivity=\(recheck.includesAllActivity)"
            )
        } catch {
            logSchedule("recheck event refused for \(name.rawValue): \(error.localizedDescription); registering without it")
            try center.startMonitoring(name, during: schedule)
        }
    }

    @objc public func unscheduleBlock(_ invoke: Invoke) throws {
        // Try to parse args to check if a specific ID was provided
        let args = try? invoke.parseArgs(UnscheduleBlockArgs.self)
        
        if let specificId = args?.id {
            // Remove only the specified schedule
            center.stopMonitoring([DeviceActivityName("redd-block-\(specificId)")])
            SharedScheduleStore.remove(id: specificId)
        } else {
            // Remove all schedules
            let allIds = SharedScheduleStore.loadAll().keys
            let activityNames = allIds.map { DeviceActivityName("redd-block-\($0)") }
            if !activityNames.isEmpty {
                center.stopMonitoring(activityNames)
            }
            // Also stop the legacy name
            center.stopMonitoring([DeviceActivityName("redd-block-schedule")])
            SharedScheduleStore.clear()
        }
        
        // Clear the named "schedule" ManagedSettingsStore to remove OS-level blocks
        // that were applied by the DeviceActivityMonitor extension.
        let scheduleStore = ManagedSettingsStore(named: .init("schedule"))
        scheduleStore.clearAllSettings()
        ShieldScheduleSnapshotWriter.persistScheduleUnion(activeEntries: [])
        // Removed schedules may change the cross-channel allowlist union.
        IOSWebPolicyApplier.reapplyWebPolicy()
        IOSAppPolicyApplier.reapplyAppPolicy()
        invoke.resolve(["success": true])
    }
    
    // MARK: - One-off DeviceActivity (pause resume / block end)
    
    /// Register a one-off DeviceActivity that starts at startTimestampMs and ends 15 minutes later.
    /// The extension will fire intervalDidStart at that time. Activity name e.g. "redd-block-resume-{blockId}" or "redd-block-end-{blockId}".
    @objc public func registerOneOffActivity(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(RegisterOneOffActivityArgs.self)
        let calendar = Calendar.current
        let now = Date()
        do {
            let timing = try OneOffActivityTiming.resolve(
                startTimestampMs: args.startTimestampMs,
                now: now,
                calendar: calendar
            )
            let schedule = DeviceActivitySchedule(
                intervalStart: timing.intervalStart,
                intervalEnd: timing.intervalEnd,
                repeats: false
            )
            let nextInterval = schedule.nextInterval
            guard timing.isResolvedIntervalSafe(nextInterval, now: now, calendar: calendar) else {
                invoke.resolve(["success": false, "error": "Screen Time returned an unsafe one-off interval"])
                return
            }

            let activityName = DeviceActivityName(args.activityName)
            center.stopMonitoring([activityName])
            try center.startMonitoring(activityName, during: schedule)
            invoke.resolve(["success": true])
        } catch {
            invoke.resolve(["success": false, "error": error.localizedDescription])
        }
    }
    
    /// Save resume payload for a block so the extension can re-apply it when the one-off activity fires.
    @objc public func setResumePayload(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(SetResumePayloadArgs.self)
        let payload = buildScheduleData(
            domains: args.domains,
            appTokenData: args.appTokenData,
            categoryTokenData: args.categoryTokenData,
            days: nil,
            mode: args.mode
        )
        guard SharedManualBlockStore.saveResumePayload(blockId: args.blockId, payload) else {
            invoke.resolve(["success": false, "error": "Failed to persist automatic restart payload"])
            return
        }
        invoke.resolve(["success": true])
    }
    
    /// Cancel the one-off restart and, for a Manual block, its saved payload.
    @objc public func cancelResume(_ invoke: Invoke) throws {
        let args = try invoke.parseArgs(CancelResumeArgs.self)
        let prefix = args.isSchedule ? "redd-schedule-resume-" : "redd-block-resume-"
        let activityName = prefix + args.blockId
        center.stopMonitoring([DeviceActivityName(activityName)])
        if !args.isSchedule {
            SharedManualBlockStore.removeResumePayload(blockId: args.blockId)
        }
        logSchedule("cancelled automatic restart \(activityName)")
        invoke.resolve(["success": true])
    }

    /// Save state to apply when a block ends (effective state without this block) so extension can apply at endTime.
    @objc public func setBlockEndState(_ invoke: Invoke) throws {
        guard isAuthorized() else {
            invoke.resolve(["success": false, "error": "Screen Time authorization not granted"])
            return
        }
        let args = try invoke.parseArgs(SetBlockEndStateArgs.self)
        let payload = buildScheduleData(
            domains: args.domains,
            appTokenData: args.appTokenData,
            categoryTokenData: args.categoryTokenData,
            days: nil,
            mode: args.mode
        )
        SharedManualBlockStore.saveBlockEndState(blockId: args.blockId, payload)
        invoke.resolve(["success": true])
    }
    
    /// Build a ScheduleBlockData from explicit domains/app/category token payloads.
    /// Optional days (Mon=0 … Sun=6) and start/end times are stored for
    /// extension-side active-segment recomputation.
    private func buildScheduleData(
        domains: [String]?,
        appTokenData: [String]?,
        categoryTokenData: [String]?,
        days: [Int]? = nil,
        startHour: Int? = nil,
        startMinute: Int? = nil,
        endHour: Int? = nil,
        endMinute: Int? = nil,
        activeFromTimestampMs: Double? = nil,
        activeUntilTimestampMs: Double? = nil,
        isPaused: Bool? = nil,
        pauseEndTimestampMs: Double? = nil,
        blocklistEmoji: String? = nil,
        blocklistName: String? = nil,
        blocklistColorHex: String? = nil,
        mode: String? = nil,
        blocklistId: String? = nil
    ) -> ScheduleBlockData {
        return ScheduleBlockData(
            domains: domains ?? [],
            appTokenData: appTokenData ?? [],
            categoryTokenData: categoryTokenData ?? [],
            days: days,
            startHour: startHour,
            startMinute: startMinute,
            endHour: endHour,
            endMinute: endMinute,
            activeFromTimestampMs: activeFromTimestampMs,
            activeUntilTimestampMs: activeUntilTimestampMs,
            isPaused: isPaused,
            pauseEndTimestampMs: pauseEndTimestampMs,
            blocklistEmoji: blocklistEmoji,
            blocklistName: blocklistName,
            blocklistColorHex: blocklistColorHex,
            mode: mode,
            blocklistId: blocklistId
        )
    }

    /// Apple enforces a 15-minute minimum DeviceActivity interval.
    /// For shorter schedules, pad the registered interval to 15 minutes and use
    /// warningTime so the extension gets a callback at the real end time.
    private func buildDeviceActivitySchedule(
        startHour: Int,
        startMinute: Int,
        endHour: Int,
        endMinute: Int,
        repeats: Bool
    ) -> DeviceActivitySchedule {
        let startComponents = DateComponents(hour: startHour, minute: startMinute)
        let actualDurationMinutes = durationMinutes(
            startHour: startHour,
            startMinute: startMinute,
            endHour: endHour,
            endMinute: endMinute
        )

        if actualDurationMinutes >= 15 {
            let endComponents = DateComponents(hour: endHour, minute: endMinute)
            return DeviceActivitySchedule(
                intervalStart: startComponents,
                intervalEnd: endComponents,
                repeats: repeats
            )
        }

        let paddedEndTotalMinutes = (startHour * 60 + startMinute + 15) % (24 * 60)
        let paddedEndComponents = DateComponents(
            hour: paddedEndTotalMinutes / 60,
            minute: paddedEndTotalMinutes % 60
        )
        let minutesBeforePaddedEnd = 15 - actualDurationMinutes

        logSchedule(
            String(format: "padding short interval %02d:%02d-%02d:%02d", startHour, startMinute, endHour, endMinute)
            + " to 15 minutes with warningTime=\(minutesBeforePaddedEnd)"
        )

        return DeviceActivitySchedule(
            intervalStart: startComponents,
            intervalEnd: paddedEndComponents,
            repeats: repeats,
            warningTime: DateComponents(minute: minutesBeforePaddedEnd)
        )
    }

    private func durationMinutes(
        startHour: Int,
        startMinute: Int,
        endHour: Int,
        endMinute: Int
    ) -> Int {
        let startTotal = startHour * 60 + startMinute
        let endTotal = endHour * 60 + endMinute
        let wrapped = (endTotal - startTotal + 24 * 60) % (24 * 60)
        return wrapped == 0 ? 24 * 60 : wrapped
    }
    
    // MARK: - Re-apply active schedule blocks after clear (pause / setSchedules with removal)
    
    /// After clearing the schedule store, re-derive enforcement for all remaining
    /// segments that are currently in their active time window. Web content and
    /// app/category shields are derived state handled by the shared appliers
    /// (allowlist-aware, cross-channel); this method owns clearing when nothing
    /// is active and the shield snapshot (the writer partitions blocklist rows
    /// vs the allowlist fallback itself).
    private func reapplyActiveScheduleBlocksToStore(entries: [ScheduleEntry]) {
        let now = Date()
        var activePairs: [(String, ScheduleBlockData)] = []
        for entry in entries {
            guard let data = SharedScheduleStore.load(id: entry.id), data.isEnforced(now: now) else { continue }
            activePairs.append((entry.id, data))
        }
        if activePairs.isEmpty {
            let scheduleStore = ManagedSettingsStore(named: .init("schedule"))
            scheduleStore.clearAllSettings()
        }
        ShieldScheduleSnapshotWriter.persistScheduleUnion(activeEntries: activePairs, now: now)
        IOSWebPolicyApplier.reapplyWebPolicy(now: now)
        IOSAppPolicyApplier.reapplyAppPolicy(now: now)
    }
    
    // MARK: - Start warnings (notifications before a focus space starts)

    /// Rebuilds the pending warnings from the saved schedules and this config.
    /// Never touches blocking, and never changes the set_schedules result.
    @objc public func setStartWarnings(_ invoke: Invoke) throws {
        let config = try invoke.parseArgs(StartWarningConfig.self)
        Task { @MainActor in
            let result = await StartWarningBooker.rebuild(config: config)
            logSchedule(
                "start warnings rebuilt enabled=\(config.enabled) status=\(result.status)"
                + " scheduled=\(result.scheduled) error=\(result.error ?? "none")"
            )
            var response: [String: Any] = [
                "success": result.error == nil,
                "status": result.status,
                "scheduled": result.scheduled
            ]
            if let error = result.error { response["error"] = error }
            invoke.resolve(response)
        }
    }

    @objc public func checkNotificationPermission(_ invoke: Invoke) throws {
        Task {
            let status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus
            invoke.resolve([
                "status": StartWarningBooker.statusString(status),
                "granted": StartWarningBooker.canDeliver(status)
            ])
        }
    }

    /// Shows the iOS prompt only while iOS has never asked; afterwards it just reports.
    @objc public func requestNotificationPermission(_ invoke: Invoke) throws {
        Task {
            let center = UNUserNotificationCenter.current()
            do {
                _ = try await center.requestAuthorization(options: [.alert, .sound])
            } catch {
                logSchedule("notification permission request failed: \(error.localizedDescription)")
            }
            let status = await center.notificationSettings().authorizationStatus
            invoke.resolve([
                "status": StartWarningBooker.statusString(status),
                "granted": StartWarningBooker.canDeliver(status)
            ])
        }
    }

    @objc public func openNotificationSettings(_ invoke: Invoke) throws {
        DispatchQueue.main.async {
            guard let url = URL(string: UIApplication.openNotificationSettingsURLString) else {
                invoke.resolve(["success": false, "error": "No notification settings link"])
                return
            }
            UIApplication.shared.open(url)
            invoke.resolve(["success": true])
        }
    }

    private func statusString(_ status: AuthorizationStatus) -> String {
        switch status {
        case .notDetermined:
            return "notDetermined"
        case .denied:
            return "denied"
        case .approved:
            return "approved"
        case .approvedWithDataAccess:
            return "approvedWithDataAccess"
        @unknown default:
            return "unknown"
        }
    }
}

// MARK: - Plugin Init

@_cdecl("init_plugin_screentime")
func initPlugin() -> Plugin {
    if #available(iOS 16.0, *) {
        return ScreentimePlugin()
    } else {
        // Fallback for iOS < 16 (shouldn't happen with deployment target 16.0)
        fatalError("Screen Time plugin requires iOS 16.0+")
    }
}
