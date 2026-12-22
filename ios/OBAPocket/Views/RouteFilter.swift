import SwiftUI

/// A sentence ending in "Get the full OneBusAway", which opens Want More.
struct WantMoreLink: View {
    let action: () -> Void
    @ViewBuilder let text: () -> Text

    /// The link itself, for the sentence to end with.
    static var link: Text {
        Text("Get the full OneBusAway", comment: "Link to the full OneBusAway app. Keep “OneBusAway” as is.")
            .foregroundStyle(Color.accentColor)
            .fontWeight(.semibold)
    }

    var body: some View {
        Button(action: action) {
            text()
                .foregroundStyle(Color.secondaryText)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(.plain)
        .accessibilityInputLabels([
            Text("Get the full OneBusAway"),
            Text("OneBusAway", comment: "Voice Control name for the link to the full OneBusAway app."),
        ])
    }
}

/// "All", then a chip per route; any number of routes can be on.
struct RouteFilter: View {
    let routes: [String]
    let picked: Set<String>
    /// A route to pick or unpick, or nil for all.
    let toggle: (String?) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // One scrolling row, or, when the text is very large (and chips
        // would run off the edge), wrapped onto as many lines as it takes.
        Group {
            if typeSize.isAccessibilitySize {
                WrappingLayout(spacing: 8) { chips }
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) { chips }
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Text("Filter by route", comment: "VoiceOver name for the row of route filters."))
    }

    @ViewBuilder private var chips: some View {
        chip(Text("All", comment: "Route filter: show every route at the stop."),
             spoken: Text("All routes", comment: "VoiceOver name for the route filter that shows every route."),
             isOn: picked.isEmpty) { toggle(nil) }
            .accessibilityIdentifier("route-all")
        ForEach(routes, id: \.self) { route in
            chip(Text(verbatim: route),
                 spoken: Text("Route \(route)", comment: "VoiceOver name for a route filter. The variable is the route’s name, such as E Line or 10."),
                 isOn: picked.contains(route)) { toggle(route) }
                .accessibilityIdentifier("route-\(route)")
        }
    }

    private func chip(_ title: Text, spoken: Text, isOn: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            title
                .font(.subheadline.weight(.semibold))
                .padding(.horizontal, 14)
                .frame(minHeight: 44)
                // Solid colours, like the cards beside them: see-through ones
                // on the panel's glass fall short of readable contrast.
                .foregroundStyle(isOn ? Color.white : Color(.label))
                .background(isOn ? Color.brandFill : Color(.systemBackground), in: .capsule)
                .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(spoken)
        .accessibilityInputLabels([title, spoken])
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}

/// Lays its views out left to right (or right to left), starting a new line
/// when the next one won't fit.
private struct WrappingLayout: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(width: proposal.width ?? .infinity, subviews: subviews)
        let width = rows.map { $0.width }.max() ?? 0
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0))
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(width: bounds.width, subviews: subviews) {
            var x = bounds.minX
            for (index, size) in zip(row.indices, row.sizes) {
                // A chip wider than the screen wraps its own text.
                subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: min(size.width, bounds.width), height: nil))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var indices: [Int] = []
        var sizes: [CGSize] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func rows(width: CGFloat, subviews: Subviews) -> [Row] {
        var rows = [Row()]
        for index in subviews.indices {
            // A chip wider than the line is measured at the line's width,
            // so the taller, wrapped chip isn't overlapped by the next row.
            var size = subviews[index].sizeThatFits(.unspecified)
            if size.width > width {
                size = subviews[index].sizeThatFits(ProposedViewSize(width: width, height: nil))
            }
            if !rows[rows.count - 1].indices.isEmpty, rows[rows.count - 1].width + spacing + size.width > width {
                rows.append(Row())
            }
            var row = rows[rows.count - 1]
            row.width += (row.indices.isEmpty ? 0 : spacing) + size.width
            row.height = max(row.height, size.height)
            row.indices.append(index)
            row.sizes.append(size)
            rows[rows.count - 1] = row
        }
        return rows
    }
}
