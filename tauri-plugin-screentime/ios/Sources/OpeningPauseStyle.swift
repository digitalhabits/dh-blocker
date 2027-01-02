//
//  OpeningPauseStyle.swift
//  Type, colours and building blocks of the pause screens. They match
//  Blocker's own (src/styles.css), so change the two together.
//

import CoreText
import SwiftUI
import UIKit

enum PauseFont {
    private static let registered: Void = {
        guard let url = Bundle.main.url(forResource: "SchibstedGrotesk-Variable-latin", withExtension: "woff2") else { return }
        CTFontManagerRegisterFontsForURL(url as CFURL, .process, nil)
    }()

    static func heading(_ size: CGFloat, relativeTo style: Font.TextStyle = .title) -> Font {
        .custom("Georgia", size: size, relativeTo: style)
    }

    static func text(_ size: CGFloat, weight: Font.Weight = .regular) -> Font {
        _ = registered
        return .custom("Schibsted Grotesk", size: size, relativeTo: .body).weight(weight)
    }
}

enum PauseColor {
    static let green = UIColor(red: 0, green: 0x5D / 255, blue: 0x53 / 255, alpha: 1)
    static let ink = UIColor(red: 0x1B / 255, green: 0x3D / 255, blue: 0x4A / 255, alpha: 1)
    static let cream = UIColor(red: 0xF5 / 255, green: 0xF1 / 255, blue: 0xEA / 255, alpha: 1)
    static let mint = UIColor(red: 0xA7 / 255, green: 0xDE / 255, blue: 0xD2 / 255, alpha: 1)
}

extension Color {
    static let pauseGreen = Color(uiColor: PauseColor.green)
    static let pauseInk = Color(uiColor: PauseColor.ink)
}

/// A titled section, like those of the focus-space editor (.editor-section).
@available(iOS 26.5, *)
struct PauseSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title)
                .font(PauseFont.text(17, weight: .bold))
                .accessibilityAddTraits(.isHeader)
            content
        }
        .foregroundStyle(Color.pauseInk)
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(uiColor: PauseColor.cream), in: .rect(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.pauseInk.opacity(0.12)) }
    }
}

/// The lighter panel inside a section that holds its options (.settings-panel).
@available(iOS 26.5, *)
struct OptionsPanel<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        VStack(spacing: 0) { content }
            .padding(.horizontal, 14)
            .background(.white.opacity(0.6), in: .rect(cornerRadius: 10))
            .overlay { RoundedRectangle(cornerRadius: 10).strokeBorder(Color.pauseInk.opacity(0.12)) }
    }
}

/// The thin line between two rows in a panel.
struct RowDivider: View {
    var body: some View { Rectangle().fill(Color.pauseInk.opacity(0.1)).frame(height: 1) }
}
