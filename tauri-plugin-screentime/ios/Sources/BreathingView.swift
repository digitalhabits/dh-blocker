//
//  BreathingView.swift
//  Shown after someone taps "Take a breath" on a shield. It opens the app by
//  itself when the countdown ends.
//

import FamilyControls
import ManagedSettings
import SwiftUI
import UIKit

@available(iOS 26.5, *)
struct BreathingView: View {
    /// nil only in the Simulator preview, where there is no real app to open.
    let token: ApplicationToken?
    /// The name chosen for this app in the settings, if any.
    let returnApp: ReturnApp?
    let config: OpeningPauseConfig
    let onClose: () -> Void

    @State private var remaining: Int
    @State private var start = Date()
    @State private var ringsCenter = CGPoint.zero
    /// Set only when people have to open the app themselves.
    @State private var isUnlocked = false
    /// The countdown must not finish while the screen animates away.
    @State private var isClosing = false

    init(token: ApplicationToken?, returnApp: ReturnApp?, config: OpeningPauseConfig, onClose: @escaping () -> Void) {
        self.token = token
        self.returnApp = returnApp
        self.config = config
        self.onClose = onClose
        _remaining = State(initialValue: config.seconds)
    }

    private var pace: BreathPace { BreathPace(seconds: config.seconds) }

    private var reminder: String {
        config.pauseAgainMinutes == OpeningPauseConfig.tomorrow
            ? "tomorrow" : "in \(OpeningPauseConfig.minutesText(config.pauseAgainMinutes))"
    }

    var body: some View {
        VStack(spacing: 20) {
            Spacer(minLength: 0)
            Text(isUnlocked ? "\(returnApp?.name ?? "Your app") is unlocked" : config.displayMessage)
                .font(PauseFont.heading(38, relativeTo: .largeTitle))
                .tracking(-0.9)
                .multilineTextAlignment(.center)
                .minimumScaleFactor(0.5)
                .layoutPriority(2)
            middle
                .frame(maxWidth: .infinity, minHeight: BreathingRings.innerRadius * 2, maxHeight: 320)
                .layoutPriority(1)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { ringsCenter = CGPoint(x: $0.midX, y: $0.midY) }
            status
                .layoutPriority(2)
            Spacer(minLength: 0)
            buttons
        }
        .font(PauseFont.text(17))
        .padding(.horizontal, 28)
        .padding(.top, 36)
        .padding(.bottom, 16)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .foregroundStyle(Color.pauseInk)
        .background {
            ZStack {
                Color(uiColor: PauseColor.cream)
                BreathingRings(pace: pace, start: start, center: ringsCenter)
            }
            .ignoresSafeArea()
        }
        .preferredColorScheme(.light)
        .task { await countDown() }
    }

    /// Inside the innermost ring.
    @ViewBuilder private var middle: some View {
        if isUnlocked {
            Image(systemName: "checkmark")
                .font(.largeTitle)
                .foregroundStyle(Color.pauseGreen)
                .accessibilityHidden(true)
        } else {
            Text("\(remaining)")
                .font(PauseFont.heading(40))
                .monospacedDigit()
                .foregroundStyle(Color.pauseGreen)
                .accessibilityLabel("\(remaining) seconds left")
                .dynamicTypeSize(...DynamicTypeSize.xLarge)
        }
    }

    private var status: some View {
        Text(isUnlocked
            ? "Open it from your Home Screen. You’ll be reminded to breathe again \(reminder)."
            : returnApp.map { "After the countdown, \($0.name) opens. You’ll be reminded to breathe again \(reminder)." }
                ?? "After the countdown, you’ll be reminded to breathe again \(reminder).")
            .multilineTextAlignment(.center)
    }

    private var buttons: some View {
        Button {
            isClosing = true
            onClose()
        } label: {
            Text(isUnlocked ? "Done" : "Not now")
                .font(PauseFont.text(17, weight: .semibold))
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
        }
        .buttonStyle(.borderedProminent)
        .tint(Color.pauseGreen)
        .frame(maxWidth: 420)
    }

    /// Runs until the pause is over, then opens the app. Closing the screen
    /// cancels it.
    private func countDown() async {
        start = Date()
        let end = start.addingTimeInterval(TimeInterval(config.seconds))
        // iOS won't open another app while something like Control Center covers us.
        while remaining > 0 || UIApplication.shared.applicationState != .active {
            do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            remaining = max(0, Int(end.timeIntervalSinceNow.rounded(.up)))
        }
        guard !isClosing else { return }
        open()
    }

    private func open() {
        if let token { OpeningPauseStore.open(token) }
        guard let returnApp, let url = returnApp.url else {
            isUnlocked = true
            return
        }
        // When this works we go to the background, which closes this screen.
        returnApp.open(url) { opened in
            guard !opened else { return }
            isUnlocked = true
        }
    }
}

@available(iOS 26.5, *)
extension ReturnApp {
    /// A web address only counts if it opens an app, not Safari.
    @MainActor
    func open(_ url: URL, completion: @escaping @MainActor (Bool) -> Void) {
        let isWeb = ["http", "https"].contains(url.scheme?.lowercased() ?? "")
        UIApplication.shared.open(url, options: isWeb ? [.universalLinksOnly: true] : [:]) { opened in
            Task { @MainActor in completion(opened) }
        }
    }
}
