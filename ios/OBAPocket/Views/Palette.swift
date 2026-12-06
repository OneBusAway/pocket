import SwiftUI
import UIKit

/// One of the app's colours in light and dark mode, each with a stronger
/// version for Increase Contrast.
struct Shades: Sendable {
    let light: RGB
    let dark: RGB
    let lightHighContrast: RGB
    let darkHighContrast: RGB

    func rgb(dark isDark: Bool, highContrast: Bool) -> RGB {
        switch (isDark, highContrast) {
        case (false, false): light
        case (true, false): dark
        case (false, true): lightHighContrast
        case (true, true): darkHighContrast
        }
    }
}

/// OneBusAway Pocket's few colours. Text colours keep at least 4.5:1
/// contrast (WCAG AA) on the system backgrounds they're drawn on, and 7:1
/// with Increase Contrast; `PaletteTests` checks.
enum Palette {
    /// OBA green, behind white text.
    static let brand = Shades(light: RGB(0x3B, 0x6E, 0x1A), dark: RGB(0x3B, 0x6E, 0x1A),
                              lightHighContrast: RGB(0x2E, 0x57, 0x14), darkHighContrast: RGB(0x2E, 0x57, 0x14))
    static let early = Shades(light: RGB(0xC0, 0x26, 0x2D), dark: RGB(0xFF, 0x7B, 0x80),
                              lightHighContrast: RGB(0xA0, 0x1C, 0x22), darkHighContrast: RGB(0xFF, 0xA3, 0xA6))
    static let late = Shades(light: RGB(0x1F, 0x5F, 0xBF), dark: RGB(0x7A, 0xB4, 0xFF),
                             lightHighContrast: RGB(0x17, 0x4A, 0x99), darkHighContrast: RGB(0xA3, 0xCC, 0xFF))
    static let onTime = Shades(light: RGB(0x1E, 0x7B, 0x34), dark: RGB(0x5D, 0xD4, 0x7A),
                               lightHighContrast: RGB(0x14, 0x5A, 0x26), darkHighContrast: RGB(0x86, 0xE5, 0x9C))
    static let scheduled = Shades(light: RGB(0x5E, 0x5E, 0x63), dark: RGB(0xAE, 0xAE, 0xB2),
                                  lightHighContrast: RGB(0x50, 0x50, 0x54), darkHighContrast: RGB(0xC7, 0xC7, 0xCC))
    /// The accent (AccentColor in the asset catalog, which must match).
    static let accent = Shades(light: RGB(0x3B, 0x6E, 0x1A), dark: RGB(0x8B, 0xC7, 0x66),
                               lightHighContrast: RGB(0x2E, 0x57, 0x14), darkHighContrast: RGB(0xA6, 0xD9, 0x85))

    /// Secondary text. The system's secondary label is lighter than 4.5:1
    /// on white, so the app uses its own grey, view by view (a list-wide
    /// style would recolour its links too). PaletteTests fails on the
    /// system's lighter text greys (`.secondary`, `secondaryLabel` and the like).
    static let secondaryText = scheduled

    /// The text colours, by name, for tests.
    static let text: [String: Shades] = [
        "early": early, "late": late, "onTime": onTime, "scheduled": scheduled, "accent": accent,
        "secondaryText": secondaryText,
    ]
}

extension Color {
    static let secondaryText = Color(Palette.secondaryText)
    static let brandFill = Color(Palette.brand)
    static let statusEarly = Color(Palette.early)
    static let statusLate = Color(Palette.late)
    static let statusOnTime = Color(Palette.onTime)
    static let statusScheduled = Color(Palette.scheduled)

    init(_ shades: Shades) {
        self.init(uiColor: UIColor { traits in
            UIColor(shades.rgb(dark: traits.userInterfaceStyle == .dark, highContrast: traits.accessibilityContrast == .high))
        })
    }

    init(_ rgb: RGB) {
        self.init(red: Double(rgb.red) / 255, green: Double(rgb.green) / 255, blue: Double(rgb.blue) / 255)
    }

    static func tone(_ tone: ArrivalTone) -> Color {
        switch tone {
        case .early: .statusEarly
        case .late: .statusLate
        case .onTime: .statusOnTime
        case .scheduled, .muted: .statusScheduled
        }
    }
}

private extension UIColor {
    convenience init(_ rgb: RGB) {
        self.init(red: CGFloat(rgb.red) / 255, green: CGFloat(rgb.green) / 255, blue: CGFloat(rgb.blue) / 255, alpha: 1)
    }
}

extension View {
    /// The big green button: "Try It with Seattle", "Show the Map".
    func primaryButton() -> some View {
        buttonStyle(.borderedProminent)
            .controlSize(.large)
            .buttonBorderShape(.roundedRectangle(radius: 14))
            .tint(.brandFill)
    }

    /// The lighter button beside or below it: "Find My Agency".
    func secondaryButton() -> some View {
        buttonStyle(.bordered)
            .controlSize(.large)
            .buttonBorderShape(.roundedRectangle(radius: 14))
    }
}
