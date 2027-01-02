//
//  OpeningPauseMatchView.swift
//  Matches a chosen app to its name, so we know which link opens it. Works like
//  the app list in Digital Habits: Launcher, and uses its catalogue.
//

import FamilyControls
import ManagedSettings
import SwiftUI

@available(iOS 26.5, *)
struct OpeningPauseMatchView: View {
    let app: ApplicationToken
    @Binding var match: ReturnApp?
    /// Closes this, or goes on to the next app.
    let onAnswer: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    /// catalog.json is a copy of the one in dh-launcher (LauncherCore).
    private static let catalog: [ReturnApp] = {
        guard let url = Bundle.main.url(forResource: "catalog", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let apps = try? JSONDecoder().decode([ReturnApp].self, from: data) else { return [] }
        return apps.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }()

    private var results: [ReturnApp] {
        let text = query.trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? Self.catalog : Self.catalog.filter { $0.name.localizedStandardContains(text) }
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if match != nil, query.isEmpty { row("Don’t continue automatically", value: nil) }
                    if let match, !Self.catalog.contains(match), query.isEmpty { row(match.name, value: match) }
                    ForEach(results) { row($0.name, value: $0) }
                    NavigationLink {
                        AddAppView(name: addedApp?.name ?? query, link: addedApp?.scheme ?? "") { choose($0) }
                    } label: {
                        Label(addLabel, systemImage: "plus.circle")
                            .font(PauseFont.text(17, weight: .semibold))
                            .foregroundStyle(Color.pauseGreen)
                    }
                } header: {
                    if query.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            // iOS draws this; we never see the name ourselves.
                            Label(app)
                                .font(PauseFont.text(20, weight: .semibold))
                                .foregroundStyle(Color.pauseInk)
                            Text("Pick the same app, to continue to it after the countdown. Not here? Search for it to add it.")
                                .font(PauseFont.text(15))
                                .fixedSize(horizontal: false, vertical: true)
                                .foregroundStyle(Color.pauseInk.opacity(0.8))
                        }
                        .textCase(nil)
                        .padding(.bottom, 6)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Color(uiColor: PauseColor.cream))
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text("Continue to").font(PauseFont.heading(20)).foregroundStyle(Color.pauseInk)
                }
                ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
            }
        }
        .tint(.pauseGreen)
        .preferredColorScheme(.light)
    }

    /// The app someone added before, so they can correct it.
    private var addedApp: ReturnApp? {
        guard query.isEmpty, let match, !Self.catalog.contains(match) else { return nil }
        return match
    }

    private var addLabel: String {
        if let addedApp { return "Edit \(addedApp.name)" }
        let text = query.trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? "Add an app" : "Add “\(text)”"
    }

    private func choose(_ app: ReturnApp?) {
        match = app
        onAnswer()
    }

    private func row(_ title: String, value: ReturnApp?) -> some View {
        Button {
            choose(value)
        } label: {
            HStack {
                Image(systemName: match == value ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(match == value ? Color.pauseGreen : Color.pauseInk.opacity(0.4))
                Text(title).font(PauseFont.text(17)).foregroundStyle(Color.pauseInk)
            }
        }
        .accessibilityAddTraits(match == value ? .isSelected : [])
    }
}

/// Adds an app that is not in our list.
@available(iOS 26.5, *)
private struct AddAppView: View {
    @State var name: String
    @State var link: String
    let onAdd: (ReturnApp) -> Void

    @State private var note: String?

    private var trimmedName: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var hasLink: Bool { !link.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    private var guess: String { ReturnApp.guessedLink(for: name) }
    private var app: ReturnApp? {
        guard !trimmedName.isEmpty else { return nil }
        guard hasLink else { return ReturnApp(name: trimmedName, scheme: guess) }
        return ReturnApp.link(from: link).map { ReturnApp(name: trimmedName, scheme: $0) }
    }

    var body: some View {
        Form {
            Section {
                TextField("Name", text: $name)
                    .autocorrectionDisabled()
            }
            Section {
                TextField(guess.isEmpty ? "Link, such as spotify://" : guess, text: $link)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                Button("Try it", action: tryLink)
                    .foregroundStyle(Color.pauseGreen)
                    .disabled(app?.url == nil)
            } header: {
                Text("Link (optional)").font(PauseFont.text(15)).textCase(nil)
            } footer: {
                VStack(alignment: .leading, spacing: 8) {
                    if let note { Text(note).foregroundStyle(.red) }
                    Text("This opens the app after the countdown. We guess it from the name. If the guess is wrong, search the web for the app’s name and “URL scheme”, or open the app yourself after the countdown.")
                        .foregroundStyle(Color.pauseInk.opacity(0.8))
                }
                .font(PauseFont.text(15))
            }
        }
        .font(PauseFont.text(17))
        .foregroundStyle(Color.pauseInk)
        .scrollContentBackground(.hidden)
        .background(Color(uiColor: PauseColor.cream))
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: link) { note = nil }
        .toolbar {
            ToolbarItem(placement: .principal) {
                Text("Add an app").font(PauseFont.heading(20)).foregroundStyle(Color.pauseInk)
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Save") { if let app { onAdd(app) } }
                    .disabled(app == nil)
            }
        }
    }

    private func tryLink() {
        guard let app, let url = app.url else { return }
        app.open(url) { opened in
            note = opened ? nil : "\(app.scheme) didn’t open an app on this device."
        }
    }
}
