//
//  OpeningPauseStyle.swift
//  Type and colours of the pause screens. They match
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
