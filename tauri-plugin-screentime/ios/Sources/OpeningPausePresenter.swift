//
//  OpeningPausePresenter.swift
//  Puts the pause's native screens over the web view: its settings, and the
//  breathing screen after someone taps "Take a breath" on a shield.
//

import ManagedSettings
import SwiftUI
import UIKit

@available(iOS 26.5, *)
@MainActor
enum OpeningPausePresenter {
    private static weak var breathing: UIViewController?

    static func start() {
        let center = NotificationCenter.default
        center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { didBecomeActive() }
        }
        // Leaving part way ends the pause without opening the app, so the
        // countdown can't be sat out somewhere else.
        center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { breathing?.dismiss(animated: false) }
        }
    }

    private static func didBecomeActive() {
        // Also catches a shield whose return iOS missed while we were away.
        OpeningPauseStore.reconcile()
        if let token = OpeningPauseStore.takeRequest() {
            showBreathing(token: token, returnApp: OpeningPauseStore.config.returnApps[token])
        }
#if targetEnvironment(simulator)
        // Shields don't work in the Simulator. Launch with `-openingPauseScreen`
        // and `shield`, `breathing` or `settings` to look at the screens there.
        guard !didShowPreview, let screen = UserDefaults.standard.string(forKey: "openingPauseScreen") else { return }
        didShowPreview = true
        let app = ReturnApp(name: "Calendar", scheme: "calshow://")
        switch screen {
        case "shield": present(ShieldPreview(app: app))
        case "breathing": showBreathing(token: nil, returnApp: app)
        case "settings": showSettings {}
        default: break
        }
#endif
    }

    static func showSettings(onClose: @escaping () -> Void) {
        weak var page: UIViewController?
        page = present(OpeningPausePage {
            page?.dismiss(animated: false, completion: onClose)
        })
    }

    static func showBreathing(token: ApplicationToken?, returnApp: ReturnApp?) {
        guard breathing == nil else { return }
        breathing = present(BreathingView(token: token, returnApp: returnApp, config: OpeningPauseStore.config) {
            breathing?.dismiss(animated: true)
        })
    }

    @discardableResult
    private static func present(_ view: some View) -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var top = scenes.first?.windows.first?.rootViewController else { return nil }
        while let next = top.presentedViewController { top = next }
        let host = UIHostingController(rootView: view)
        host.modalPresentationStyle = .fullScreen
        top.present(host, animated: false)
        return host
    }

#if targetEnvironment(simulator)
    private static var didShowPreview = false

    /// A copy of the shield, which iOS draws from ShieldConfigurationExtension.
    private struct ShieldPreview: View {
        let app: ReturnApp
        @Environment(\.dismiss) private var dismiss

        var body: some View {
            VStack(spacing: 26) {
                Spacer()
                BreathingRingsIcon().frame(width: 96, height: 96)
                Text(OpeningPauseStore.config.displayMessage).font(.title.weight(.semibold)).multilineTextAlignment(.center)
                Spacer()
                Button { dismiss() } label: {
                    Text("Not now").fontWeight(.semibold).foregroundStyle(.white).frame(maxWidth: .infinity, minHeight: 50)
                        .background(Color.pauseGreen, in: .capsule)
                }
                Button("Take a breath to open \(app.name)") { showBreathing(token: nil, returnApp: app) }
                    .fontWeight(.semibold)
            }
            .foregroundStyle(Color.pauseInk)
            .padding(28)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color(uiColor: PauseColor.cream))
            .preferredColorScheme(.light)
        }
    }

    private struct BreathingRingsIcon: View {
        var body: some View {
            ZStack {
                ForEach([1, 0.72, 0.44], id: \.self) { size in
                    Circle().fill(Color(uiColor: PauseColor.mint).opacity(0.35))
                        .overlay { Circle().stroke(Color.pauseGreen.opacity(0.45), lineWidth: 1) }
                        .scaleEffect(size)
                }
            }
        }
    }
#endif
}

/// The settings as a page of Blocker's own: a back arrow and the title on top,
/// like its other full-screen pages (.mobile-modal-header in src/styles.css).
@available(iOS 26.5, *)
private struct OpeningPausePage: View {
    let onBack: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onBack) {
                    Image(systemName: "chevron.left").font(.system(size: 19, weight: .semibold)).frame(width: 40, height: 40)
                }
                .accessibilityLabel("Back")
                Text("Pause before opening").font(PauseFont.heading(23)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
            }
            .foregroundStyle(Color.pauseInk)
            .padding(.horizontal, 18)
            .padding(.vertical, 6)
            RowDivider()
            OpeningPauseSettingsView()
                .background(.white)
        }
        .background(Color(uiColor: PauseColor.cream))
        .preferredColorScheme(.light)
    }
}
