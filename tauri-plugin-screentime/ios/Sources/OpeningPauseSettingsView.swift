//
//  OpeningPauseSettingsView.swift
//  Which apps are paused, how long it lasts and what it says.
//

import FamilyControls
import ManagedSettings
import SwiftUI

@available(iOS 26.5, *)
struct OpeningPauseSettingsView: View {
    /// Side by side on an iPad.
    @Environment(\.horizontalSizeClass) private var width
    @State private var config = OpeningPauseStore.config
    @State private var isPicking = false
    @State private var appsBeforePicking: Set<ApplicationToken> = []
    /// Apps to match to a name, the one on screen first.
    @State private var toMatch: [AppToMatch] = []
    @State private var errorMessage: String?

    private struct AppToMatch: Identifiable {
        let id: ApplicationToken
    }

    /// A set has no order, so without sorting the rows would swap places.
    private var apps: [ApplicationToken] {
        config.selection.applicationTokens
            .map { (token: $0, key: (try? JSONEncoder().encode($0))?.base64EncodedString() ?? "") }
            .sorted { $0.key < $1.key }
            .map(\.token)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Take a breath, then decide if you still want to go in.")
                    .font(PauseFont.text(17))
                    .foregroundStyle(Color.pauseInk.opacity(0.8))
                let sections = width == .regular
                    ? AnyLayout(HStackLayout(alignment: .top, spacing: 16)) : AnyLayout(VStackLayout(spacing: 16))
                sections {
                    appsSection
                    countdownSection
                }
            }
            .padding(.horizontal, width == .regular ? 32 : 18)
            .padding(.vertical, 16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollDismissesKeyboard(.interactively)
        .tint(.pauseGreen)
        // Closing the sheet without an answer ends the questions.
        .sheet(item: Binding { toMatch.first } set: { if $0 == nil { toMatch = [] } }) { app in
            OpeningPauseMatchView(app: app.id, match: $config.returnApps[app.id]) { toMatch.removeFirst() }
        }
        .familyActivityPicker(isPresented: $isPicking, selection: $config.selection)
        .onChange(of: isPicking) {
            if !isPicking { matchNewApps() }
        }
        .onChange(of: config) { old, new in
            OpeningPauseStore.config = new
            // The message and lengths are read when needed; only this moves shields.
            if old.selection != new.selection {
                OpeningPauseStore.reconcile()
            }
        }
    }

    private var appsSection: some View {
        PauseSection(title: "What to pause before") {
            Button(action: chooseApps) {
                Label("Add apps", systemImage: "circle.grid.3x3.fill")
                    .font(PauseFont.text(17, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity, minHeight: 46)
                    .background(Color.pauseGreen, in: .rect(cornerRadius: 8))
            }
            if let errorMessage {
                Text(errorMessage).font(PauseFont.text(15)).foregroundStyle(.red)
            }
            Text(appsInstruction)
                .font(PauseFont.text(15))
                .foregroundStyle(Color.pauseInk.opacity(0.8))
                .fixedSize(horizontal: false, vertical: true)
            if !apps.isEmpty {
                OptionsPanel {
                    ForEach(apps, id: \.self) { token in
                        if token != apps.first { RowDivider() }
                        Button { toMatch = [AppToMatch(id: token)] } label: {
                            appRow(Label(token), match: config.returnApps[token])
                        }
                    }
                }
            }
        }
    }

    private var appsInstruction: String {
        if apps.count > OpeningPauseConfig.maxApps {
            return "\(apps.count) apps chosen. iOS allows \(OpeningPauseConfig.maxApps) at most, so remove some."
        }
        if !apps.isEmpty {
            return "To have an app open by itself after the countdown, choose it again on its right. Apple doesn’t tell us which apps you chose."
        }
        if AuthorizationCenter.shared.authorizationStatus == .approved { return "Pick as many as you like." }
        // Apple's prompt makes "Don't Allow" the big blue button.
        return "Pick as many as you like. When iOS asks about Screen Time, tap “Continue”, not the blue button."
    }

    private func appRow(_ label: some View, match: ReturnApp?) -> some View {
        HStack {
            label.foregroundStyle(Color.pauseInk)
            Spacer()
            Image(systemName: "arrow.right")
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Color.pauseInk.opacity(0.4))
                .accessibilityLabel("continues to")
            // A filled-in value, or a gap to fill in, like in Shortcuts.
            Text(match?.name ?? "Choose app")
                .foregroundStyle(Color.pauseGreen.opacity(match == nil ? 0.8 : 1))
                .lineLimit(1)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(Color(uiColor: PauseColor.mint).opacity(match == nil ? 0 : 0.45), in: .capsule)
                .overlay {
                    if match == nil {
                        Capsule().strokeBorder(Color.pauseGreen.opacity(0.45), style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
                    }
                }
        }
        .font(PauseFont.text(17))
        .frame(minHeight: 50)
        .contentShape(.rect)
    }

    private var countdownSection: some View {
        PauseSection(title: "The countdown") {
            OptionsPanel {
                VStack(spacing: 6) {
                    HStack {
                        Text("How long to wait")
                        Spacer()
                        Text("\(config.seconds) seconds")
                            .font(PauseFont.text(15, weight: .semibold))
                            .foregroundStyle(Color.pauseGreen)
                            .monospacedDigit()
                    }
                    .accessibilityHidden(true)
                    Slider(value: seconds, in: 5...120) { Text("How long to wait") }
                        .accessibilityValue("\(config.seconds) seconds")
                }
                .padding(.vertical, 12)
                RowDivider()
                HStack {
                    Text("What it says")
                    TextField(OpeningPauseConfig.defaultMessage, text: $config.message)
                        .multilineTextAlignment(.trailing)
                        .submitLabel(.done)
                }
                .frame(minHeight: 50)
                RowDivider()
                HStack {
                    Text("Pause again")
                    Spacer()
                    Picker("Pause again", selection: $config.pauseAgainMinutes) {
                        ForEach([1, 5, 10, 15, 30, 60], id: \.self) {
                            Text("after \(OpeningPauseConfig.minutesText($0))").tag($0)
                        }
                        Text("tomorrow").tag(OpeningPauseConfig.tomorrow)
                    }
                    .labelsHidden()
                    .fixedSize()
                    .padding(.trailing, -12)
                }
                .frame(minHeight: 50)
            }
        }
        .font(PauseFont.text(17))
    }

    /// In steps of 5. The slider's own `step` would draw a dot for each.
    private var seconds: Binding<Double> {
        Binding { Double(config.seconds) } set: { config.seconds = Int(($0 / 5).rounded()) * 5 }
    }

    /// Asks about each new app straight away. Without a match we can't open it
    /// after the countdown, and the row is easy to overlook.
    private func matchNewApps() {
        Task {
            // Apple's picker has to be gone before the next sheet can open.
            try? await Task.sleep(for: .milliseconds(700))
            guard !isPicking, toMatch.isEmpty else { return }
            toMatch = apps.filter { !appsBeforePicking.contains($0) && config.returnApps[$0] == nil }.map(AppToMatch.init)
        }
    }

    /// iOS only shows its question the first time. After that this goes straight to the list.
    private func chooseApps() {
        errorMessage = nil
        Task {
            do {
                try await AuthorizationCenter.shared.requestAuthorization(for: .individual)
                appsBeforePicking = config.selection.applicationTokens
                isPicking = true
            } catch FamilyControlsError.authorizationCanceled {
                errorMessage = "Screen Time access is off. Tap “Add apps” again, then “Continue”."
            } catch {
                errorMessage = "Screen Time access wasn’t granted: \(error.localizedDescription)"
            }
        }
    }
}
