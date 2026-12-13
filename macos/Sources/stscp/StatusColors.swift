// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import AppKit
import SwiftUI

/// Text colors for errors, warnings and success that keep at least 4.5:1 contrast in light and
/// dark mode (the system red, orange and green are too light for text on a white window).
/// The same values as `ui::themed` on Linux.
extension Color {
    static let errorText = Color(nsColor: .stscpDynamic(light: (0xb2, 0x1a, 0x26), dark: (0xff, 0x7b, 0x72)))
    static let warningText = Color(nsColor: .stscpDynamic(light: (0x9a, 0x4d, 0x00), dark: (0xf8, 0xb2, 0x4b)))
    static let successText = Color(nsColor: .stscpDynamic(light: (0x1a, 0x7f, 0x37), dark: (0x57, 0xe3, 0x89)))
}

extension NSColor {
    static func stscpDynamic(light: (Int, Int, Int), dark: (Int, Int, Int)) -> NSColor {
        func color(_ rgb: (Int, Int, Int)) -> NSColor {
            NSColor(srgbRed: CGFloat(rgb.0) / 255, green: CGFloat(rgb.1) / 255, blue: CGFloat(rgb.2) / 255, alpha: 1)
        }
        return NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? color(dark) : color(light)
        }
    }
}
