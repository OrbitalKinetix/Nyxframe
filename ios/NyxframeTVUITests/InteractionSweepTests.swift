import UIKit
import XCTest

/// Drives every Apple TV screen with the remote the way a person would: down every row,
/// right along every row, a press on each button and on the first cards of a row, then Back.
/// Records, per screen:
///   crash      the app closed after a press or Back
///   error      a press led to an error screen ("Couldn't load", "Something went wrong")
///   retry      an error screen that went away after one Try Again (a passing state: a network
///              blip, or another sweep job holding a toggle on the shared test account); listed only
///   back       Back didn't return to the screen the press came from
///   focus      focus jumped to the tab bar, got stuck, or wasn't restored after Back
///   noop       a card press that changed nothing
///   overlap    two pieces of text / buttons drawn over each other (frames from the
///              accessibility tree; rank numerals over their tiles and content scrolled
///              under the bars don't count)
///   tabbar     a tab bar item cut off by the bar
///   toggle     a toggle (Follow, Like, Save ...) that didn't switch back when pressed again
/// Each finding has a small screenshot; every screen also gets one per row. The findings and
/// what each press did are attached as "<screen> sweep.json".
///
/// Every interaction is pressed, account ones included, signed in as the admin test account
/// (TestAccount): toggles are pressed on and back off, every item of a menu or dialog is pressed
/// (the menu reopened for each), and the account is reset before and after each test so no real
/// account keeps a follow, block or like from it. Sign out is the one exception in the walk: it
/// has its own test, the last one of SweepYouTests.
///
/// Not part of the normal UI check (skipped there): dispatch tvOS UI check with sweep=true.
class SweepCase: XCTestCase {
    let remote = XCUIRemote.shared
    var app = XCUIApplication()

    private var screen = ""
    private var launchTab = "home"
    private var launchURL: String?
    private var path: [XCUIRemote.Button] = []
    private var findings: [[String: Any]] = []
    private var presses: [[String: Any]] = []
    private var seen = Set<String>()
    /// Unresponsive cards per layout ("x/width"), reported in sweep.json as "noopRows".
    private var noopRows: [String: Int] = [:]
    private var pressedLabels = Set<String>()
    private var shotCount = 0
    private var noPress = Set<String>()

    private static let screenRect = CGRect(x: 0, y: 0, width: 1920, height: 1080)
    /// Only sign out waits for its own test (it ends the session the rest of the walk uses).
    private static let deny = ["sign out", "log out"]
    /// Presses that change the account's relations: the account is reset after each.
    private static let relational = ["block", "mute", "restrict", "follow", "like", "heart"]
    /// The app's own error screens (TVMessageView titles and the player's error overlay); plain
    /// words like "error" also turn up in comments and descriptions.
    private static let avkitLabels: Set<String> = ["Audio", "Subtitles", "Video", "Speed", "Info", "Episodes"]
    private static let errorWords = ["couldn't load", "something went wrong", "can't be played", "couldn't play", "no connection"]

    override func setUp() {
        continueAfterFailure = true
        TestAccount.reset()
    }

    override func tearDown() {
        TestAccount.reset()
        super.tearDown()
    }

    // MARK: - Launching

    private func start() {
        app = XCUIApplication()
        app.launchEnvironment["NYX_UI_TAB"] = launchTab
        app.launchEnvironment["NYX_UI_TOKEN"] = TestAccount.token()
        app.launch()
        sleep(14)
        if let url = launchURL, let u = URL(string: url) {
            app.open(u)
            sleep(8)
        }
    }

    /// Starts the screen again and walks the same path back to where the sweep was.
    private func relaunch() {
        app.terminate()
        start()
        for b in path {
            remote.press(b)
            usleep(b == .select ? 1_500_000 : 450_000)
        }
        sleep(2)
    }

    private func move(_ b: XCUIRemote.Button, _ times: Int = 1) {
        for _ in 0..<times {
            remote.press(b)
            path.append(b)
            usleep(650_000)
        }
        usleep(600_000)
    }

    // MARK: - The tree

    struct Node {
        let type: XCUIElement.ElementType
        let label: String
        let identifier: String
        let value: String
        let frame: CGRect
        let focused: Bool
        let inBar: Bool
        /// `frame` cut to every container the app marks "nyx.clipped" (XCUITest frames
        /// ignore clipping): what's actually drawn. Only the overlap check uses it.
        var visible: CGRect
        var key: String { "\(type.rawValue)|\(label)" }
        var sig: String { "\(key)@\(Int(frame.midX)),\(Int(frame.midY))" }
        var isCard: Bool { frame.width >= 240 && frame.height >= 130 }
        var json: [String: Any] {
            ["type": Int(type.rawValue), "label": String(label.prefix(80)),
             "frame": [Int(frame.minX), Int(frame.minY), Int(frame.width), Int(frame.height)]]
        }
    }

    func nodes() -> [Node] {
        guard app.state == .runningForeground, let snap = try? app.snapshot() else { return [] }
        var out: [Node] = []
        func walk(_ s: XCUIElementSnapshot, _ inBar: Bool, _ clip: CGRect) {
            let bar = inBar || s.elementType == .tabBar
            out.append(Node(type: s.elementType, label: s.label, identifier: s.identifier, value: (s.value as? String) ?? "",
                            frame: s.frame, focused: s.hasFocus, inBar: bar, visible: s.frame.intersection(clip)))
            let inner = s.identifier == "nyx.clipped" ? clip.intersection(s.frame) : clip
            for c in s.children { walk(c, bar, inner) }
        }
        walk(snap, false, .infinite)
        return out
    }

    private func focused(_ ns: [Node]) -> Node? { ns.last { $0.focused && $0.type != .application && $0.type != .window } }

    /// An error screen with focus on its Try Again button: wait, press it once, look again.
    /// True when the error is gone (it was passing), false when it stays or can't be retried.
    private func recoversOnRetry(_ error: String) -> Bool {
        guard focused(nodes())?.label == "Try Again" else { return false }
        sleep(6)
        remote.press(.select)
        sleep(5)
        let now = nodes()
        return !now.isEmpty && !now.contains { $0.type == .staticText && $0.label == error }
    }

    private func labels(_ ns: [Node]) -> Set<String> {
        // Label and value: a selection shown only as an accessibility value still counts as a change.
        Set(ns.filter { ($0.type == .staticText || $0.type == .button) && !$0.label.isEmpty && !$0.inBar }
            .map { $0.value.isEmpty ? $0.label : "\($0.label) = \($0.value)" })
    }

    private func jaccard(_ a: Set<String>, _ b: Set<String>) -> Double {
        let u = a.union(b).count
        return u == 0 ? 1 : Double(a.intersection(b).count) / Double(u)
    }

    // MARK: - Recording

    func shot(_ name: String) {
        let img = XCUIScreen.main.screenshot().image
        let size = CGSize(width: 1280, height: 720)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let small = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            img.draw(in: CGRect(origin: .zero, size: size))
        }
        guard let data = small.jpegData(compressionQuality: 0.72) else { return }
        let a = XCTAttachment(data: data, uniformTypeIdentifier: "public.jpeg")
        a.name = String(format: "%@ %03d %@", screen, shotCount, name)
        shotCount += 1
        a.lifetime = .keepAlways
        add(a)
    }

    private func record(_ kind: String, _ message: String, at step: String, nodes extra: [Node] = [], dedupe: String? = nil) {
        let key = "\(kind)|\(dedupe ?? message)"
        guard !seen.contains(key) else { return }
        seen.insert(key)
        let shotName = "\(kind) \(findings.count + 1)"
        if app.state == .runningForeground { shot(shotName) }
        findings.append(["kind": kind, "message": message, "step": step,
                         "shot": "\(screen) \(String(format: "%03d", shotCount - 1)) \(shotName)",
                         "nodes": extra.map(\.json)])
        if kind == "crash" || kind == "back" || kind == "error" {
            XCTFail("\(screen): \(message) (\(step))")
        }
    }

    // MARK: - Checks

    /// `text` sits in the top of `card`'s frame, the room left for the focus lift.
    private func headingInLiftRoom(_ text: Node, _ card: Node) -> Bool {
        text.type == .staticText && card.type == .button && card.isCard
            && text.frame.maxY <= card.frame.minY + 0.4 * card.frame.height
            && text.frame.height < 0.3 * card.frame.height
    }

    private func isNumeral(_ s: String) -> Bool { !s.isEmpty && s.count <= 3 && s.allSatisfy(\.isNumber) }

    private func check(_ ns: [Node], at step: String) {
        let bar = ns.first { $0.type == .tabBar }?.frame
        if let bar, bar.minY >= 0, bar.maxY <= Self.screenRect.maxY {
            for n in ns where n.inBar && n.type == .button && !n.label.isEmpty {
                if !bar.insetBy(dx: -2, dy: -2).contains(n.frame) || !Self.screenRect.contains(n.frame) {
                    record("tabbar", "tab “\(n.label)” is cut off by the tab bar", at: step, nodes: [n], dedupe: n.label)
                }
            }
        }
        // Explore's section chips form a second bar; content scrolls under both.
        let chipLabels: Set<String> = ["Browse", "Trending", "Channels", "Night Gallery"]
        let chips = ns.filter { $0.type == .button && chipLabels.contains($0.label) && !$0.inBar }
        var header = bar ?? .null
        if chips.count >= 3, let top = chips.map(\.frame.minY).min(), let bottom = chips.map(\.frame.maxY).max() {
            header = header.union(CGRect(x: 0, y: top, width: Self.screenRect.width, height: bottom - top))
        }
        func inHeader(_ n: Node) -> Bool { n.inBar || (chips.count >= 3 && chipLabels.contains(n.label) && n.type == .button) }

        let kinds: Set<XCUIElement.ElementType> = [.button, .staticText, .cell, .link, .textField, .searchField]
        let cands = ns.filter { n in
            guard kinds.contains(n.type), n.visible.width > 4, n.visible.height > 4 else { return false }
            guard n.type == .button || !n.label.isEmpty else { return false }
            // Not drawn: elements parked at the screen's corner (a hidden player panel) and
            // one-letter index labels (A to Z lists keep them for VoiceOver only).
            if n.visible.minX == 0 && n.visible.minY == 0 && n.visible.width < Self.screenRect.width / 2 { return false }
            if n.type == .staticText && n.label.count == 1 && n.visible.width < 24 { return false }
            let vis = n.visible.intersection(Self.screenRect)
            return !vis.isNull && vis.width * vis.height >= 0.5 * n.visible.width * n.visible.height
        }
        for i in 0..<cands.count {
            for j in (i + 1)..<cands.count {
                let a = cands[i], b = cands[j]
                if a.visible.insetBy(dx: -3, dy: -3).contains(b.visible) || b.visible.insetBy(dx: -3, dy: -3).contains(a.visible) { continue }
                let inter = a.visible.intersection(b.visible)
                guard !inter.isNull, inter.width > 6, inter.height > 6 else { continue }
                let ratio = inter.width * inter.height / min(a.visible.width * a.visible.height, b.visible.width * b.visible.height)
                guard ratio > 0.12 else { continue }
                // Content scrolled under the tab bar / section chips is hidden by them.
                if inHeader(a) != inHeader(b) { continue }
                if !inHeader(a), !header.isNull, a.visible.intersects(header) || b.visible.intersects(header) { continue }
                // Trending's big rank numbers sit on their tiles on purpose.
                if (isNumeral(a.label) && b.type == .button) || (isNumeral(b.label) && a.type == .button) { continue }
                // The focused card grows a little over its neighbours.
                if (a.focused || b.focused) && ratio < 0.3 { continue }
                // The Home marquee's slanted panels overlap their neighbours by design.
                if a.identifier == "nyx.marquee" || b.identifier == "nyx.marquee" { continue }
                // Rows of a list: their frames include the focus lift's room above and below.
                if a.type == b.type, abs(a.visible.minX - b.visible.minX) < 8, abs(a.visible.width - b.visible.width) < 20,
                   inter.width >= 0.9 * min(a.visible.width, b.visible.width), ratio < 0.35 { continue }
                // A card's frame includes room for the focus lift: a heading inside that room isn't
                // drawn over the card.
                if headingInLiftRoom(a, b) || headingInLiftRoom(b, a) { continue }
                // AVKit's own (hidden) labels inside an embedded player.
                if Self.avkitLabels.contains(a.label) || Self.avkitLabels.contains(b.label) { continue }
                let la = a.label.isEmpty ? "(\(a.type.rawValue))" : a.label
                let lb = b.label.isEmpty ? "(\(b.type.rawValue))" : b.label
                record("overlap", "“\(la.prefix(60))” overlaps “\(lb.prefix(60))” (\(Int(ratio * 100))%)",
                       at: step, nodes: [a, b], dedupe: "\(la.prefix(40))|\(lb.prefix(40))")
            }
        }
        for n in ns where n.type == .staticText {
            let l = n.label.lowercased()
            if Self.errorWords.contains(where: { l.hasPrefix($0) }) && l.count < 80 {
                if recoversOnRetry(n.label) {
                    // A passing state: a network blip, or another sweep job holding a toggle on the
                    // shared test account (a block for a moment). Listed, not failed.
                    record("retry", "“\(n.label)” on screen, gone after one Try Again", at: step, nodes: [n], dedupe: n.label)
                } else {
                    record("error", "“\(n.label)” on screen", at: step, nodes: [n], dedupe: n.label)
                }
            }
        }
    }

    private func canPress(_ n: Node) -> Bool {
        if n.inBar || noPress.contains(n.label) { return false }
        guard n.type == .button || n.type == .cell || n.type == .link else { return false }
        let l = n.label.lowercased()
        if l.split(separator: " ").count <= 6, Self.deny.contains(where: { l.contains($0) }) { return false }
        return true
    }

    /// Select on the focused item, see what happened, and come back.
    private func pressAndReturn(_ f: Node, at step: String) {
        let beforeNodes = nodes()
        let before = labels(beforeNodes)
        remote.press(.select)
        sleep(3)
        guard app.state == .runningForeground else {
            presses.append(["label": f.label, "step": step, "result": "crash"])
            record("crash", "pressing “\(f.label)” closed the app", at: step, nodes: [f])
            relaunch()
            return
        }
        let afterNodes = nodes()
        let after = labels(afterNodes)
        let now = focused(afterNodes)
        let stayed = now.map { $0.type == f.type && abs($0.frame.midY - f.frame.midY) < 40 && abs($0.frame.midX - f.frame.midX) < 80 } ?? false
        if stayed, let now {
            let changed = before != after || now.label != f.label
            if changed { check(afterNodes, at: "\(step), after pressing \(f.label)") }
            if now.label != f.label {
                // A toggle (Follow -> Following, Like -> Liked ...): press it back.
                remote.press(.select)
                sleep(3)
                let back = focused(nodes())
                let ok = back?.label == f.label
                presses.append(["label": f.label, "step": step, "result": ok ? "toggled and back" : "toggled, not back (\(back?.label ?? "-"))"])
                if !ok {
                    record("toggle", "“\(f.label)” became “\(now.label)” and didn't switch back (now “\(back?.label ?? "nothing")”)", at: step, nodes: [f])
                }
            } else {
                presses.append(["label": f.label, "step": step, "result": changed ? "in place" : "nothing"])
                if !changed && f.isCard {
                    // One finding per layout (cards at the same x and width, e.g. a list of
                    // comment rows); later rows of it only add to its count.
                    let layout = "\(Int(f.frame.minX))/\(Int(f.frame.width))"
                    noopRows[layout, default: 0] += 1
                    record("noop", "pressing “\(f.label)” did nothing", at: step, nodes: [f], dedupe: layout)
                }
            }
            if isRelational(f.label) { TestAccount.reset() }
            return
        }
        // Something opened (a page, the player, a menu or a dialog).
        shot("opened \(f.label.prefix(40))")
        check(afterNodes, at: "\(step), opened \(f.label)")
        // A real menu or dialog is its own kind of element (in-place changes, like a filter chip
        // swapping a row, are not).
        let overlayKinds: Set<XCUIElement.ElementType> = [.menu, .menuItem, .alert, .sheet, .dialog, .popover]
        let overlayBefore = beforeNodes.contains { overlayKinds.contains($0.type) }
        if !overlayBefore, afterNodes.contains(where: { overlayKinds.contains($0.type) }) {
            // A menu or dialog over the screen: press each of its items.
            walkOverlay(of: f, before: before, at: step)
            return
        }
        // Back until we're home again: only pressed again while still on what opened (a player's
        // first Back just hides its controls), never once the screen has changed (another Back on
        // a root screen would leave the app).
        let opened = after
        // What only the opened screen shows; once that's gone, Back has done its job.
        let openedOnly = opened.subtracting(before)
        func stillOpen(_ now: Set<String>) -> Bool {
            guard !openedOnly.isEmpty else { return jaccard(opened, now) >= 0.6 }
            return Double(now.intersection(openedOnly).count) >= 0.5 * Double(openedOnly.count)
        }
        var backs = 0
        var backNodes = afterNodes
        var atBar = false
        while backs < 3 {
            remote.press(.menu)
            backs += 1
            sleep(3)
            guard app.state == .runningForeground else { break }
            backNodes = nodes()
            // Focus up in the tab bar: this was an in-place change on a tab's own screen (a search
            // tag, a Watch chip); one more Back would leave the app.
            if focused(backNodes)?.inBar == true { atBar = true; break }
            if focusIsOn(f) || !stillOpen(labels(backNodes)) { break }
            // Still open: give a slow runner time to finish the Back already pressed before
            // pressing again (two queued Backs would pop the page and then leave the app). A
            // Back the app really ignored is still open after the wait and gets pressed again.
            sleep(5)
            guard app.state == .runningForeground else { break }
            backNodes = nodes()
            if focused(backNodes)?.inBar == true { atBar = true; break }
            if focusIsOn(f) || !stillOpen(labels(backNodes)) { break }
        }
        guard app.state == .runningForeground else {
            presses.append(["label": f.label, "step": step, "result": "back left the app"])
            if app.state == .notRunning {
                record("crash", "the app closed after Back from “\(f.label)”", at: step, nodes: [f])
            } else {
                record("back", "Back from “\(f.label)” left the app", at: step, nodes: [f])
            }
            relaunch()
            return
        }
        if atBar {
            presses.append(["label": f.label, "step": step, "result": "changed in place (Back went to the tab bar)"])
            relaunch()
            return
        }
        let home = focusIsOn(f) || !stillOpen(labels(backNodes))
        if !home {
            let stuck = stillOpen(labels(backNodes))
            presses.append(["label": f.label, "step": step, "result": stuck ? "back didn't close it" : "back went elsewhere"])
            record("back", stuck ? "\(backs) presses of Back didn't close what “\(f.label)” opened"
                                 : "Back from “\(f.label)” went to another screen, not \(screen)", at: step, nodes: [f])
            relaunch()
            return
        }
        presses.append(["label": f.label, "step": step, "result": backs > 2 ? "opened (Back took \(backs) presses)" : "opened"])
        if backs > 2 {
            record("slowback", "closing what “\(f.label)” opened took \(backs) presses of Back", at: step, nodes: [f], dedupe: "slow")
        }
        if focusIsOn(f) { return }
        let g = focused(backNodes)
        record("focus", "after Back from “\(f.label)” focus moved to “\(g?.label ?? "nothing")”",
               at: step, nodes: [f] + (g.map { [$0] } ?? []), dedupe: f.label)
        relaunch()
    }

    private func isRelational(_ label: String) -> Bool {
        let l = label.lowercased()
        return Self.relational.contains { l.contains($0) }
    }

    /// The labels of a menu/dialog's items, top to bottom (focus is inside it).
    private func overlayItems() -> [String] {
        for _ in 0..<12 {
            remote.press(.up)
            usleep(300_000)
        }
        sleep(1)
        var items: [String] = []
        var last = ""
        for _ in 0..<14 {
            guard let g = focused(nodes()), g.sig != last else { break }
            last = g.sig
            if !g.label.isEmpty && !items.contains(g.label) { items.append(g.label) }
            remote.press(.down)
            usleep(600_000)
        }
        return items
    }

    /// Focus is on `f` again (by kind and place: its label may have changed, e.g. a filter chip).
    private func focusIsOn(_ f: Node) -> Bool {
        guard let g = focused(nodes()) else { return false }
        // The same card, even while it's still lifting or the page settles after Back.
        if g.type == f.type && !f.label.isEmpty && g.label == f.label { return true }
        return g.type == f.type && abs(g.frame.midX - f.frame.midX) < 80 && abs(g.frame.midY - f.frame.midY) < 40
    }

    /// Back from a menu/dialog (or what one of its items opened) to `f`; false (after recording
    /// it and relaunching) when that fails.
    private func backTo(_ f: Node, from what: String, at step: String) -> Bool {
        for _ in 0..<3 {
            guard app.state == .runningForeground else { break }
            if focusIsOn(f) { return true }
            remote.press(.menu)
            sleep(3)
        }
        if app.state == .runningForeground && focusIsOn(f) { return true }
        if app.state == .runningForeground || app.state == .runningBackground {
            record("back", "Back from “\(what)” didn't return to “\(f.label)” on \(screen)", at: step, dedupe: what)
        } else {
            record("crash", "the app closed after “\(what)”", at: step)
        }
        relaunch()
        return false
    }

    /// Opens `f`'s menu/dialog once per item and presses that item, then comes back.
    private func walkOverlay(of f: Node, before: Set<String>, at step: String) {
        let items = overlayItems()
        guard backTo(f, from: f.label, at: step) else { return }
        presses.append(["label": f.label, "step": step, "result": "menu: \(items.joined(separator: " | "))"])
        for item in items {
            guard focusIsOn(f) else {
                record("focus", "after the menu of “\(f.label)” focus wasn't back on it", at: step, dedupe: "menu \(f.label)")
                relaunch()
                guard focusIsOn(f) else { return }
                continue
            }
            let what = "\(f.label) › \(item)"
            if Self.deny.contains(where: { item.lowercased().contains($0) }) {
                presses.append(["label": what, "step": step, "result": "left for its own test"])
                continue
            }
            remote.press(.select)
            sleep(2)
            for _ in 0..<12 {
                remote.press(.up)
                usleep(300_000)
            }
            var found = false
            for _ in 0..<14 {
                if focused(nodes())?.label == item { found = true; break }
                remote.press(.down)
                usleep(500_000)
            }
            guard found else {
                record("focus", "couldn't reach “\(item)” in the menu of “\(f.label)”", at: step)
                _ = backTo(f, from: what, at: step)
                continue
            }
            remote.press(.select)
            sleep(3)
            guard app.state == .runningForeground else {
                presses.append(["label": what, "step": step, "result": "crash"])
                record("crash", "pressing “\(what)” closed the app", at: step)
                relaunch()
                continue
            }
            let ns = nodes()
            let opened = !focusIsOn(f)
            if opened { shot("after \(what.prefix(50))") }
            check(ns, at: "\(step), after \(what)")
            presses.append(["label": what, "step": step, "result": opened ? "opened" : "applied"])
            if isRelational(item) || isRelational(f.label) { TestAccount.reset() }
            guard backTo(f, from: what, at: step) else { continue }
        }
    }

    private func maybePress(_ f: Node, cardsPressed: inout Int, cardsPerRow: Int, at step: String) {
        // Site-wide radio controls (skip, station, play now for everyone): the test account
        // has owner rights, but these change what every real listener hears and can't be
        // undone, so they're listed, not pressed.
        if f.identifier.hasPrefix("nyx.broadcast") {
            if !pressedLabels.contains(f.label) {
                pressedLabels.insert(f.label)
                presses.append(["label": f.label, "step": step, "result": "not pressed: changes the radio for every listener"])
            }
            return
        }
        guard canPress(f) else { return }
        if f.isCard {
            guard cardsPressed < cardsPerRow else { return }
            cardsPressed += 1
        } else {
            guard !pressedLabels.contains(f.label) else { return }
            pressedLabels.insert(f.label)
        }
        pressAndReturn(f, at: step)
    }

    // MARK: - The sweep

    /// `prefix` takes focus from the launch state to the first row to walk (default: down
    /// once, off the tab bar).
    func sweep(_ name: String, tab: String, url: String? = nil, prefix: [XCUIRemote.Button] = [.down],
               rows: Int = 14, perRow: Int = 7, cardsPerRow: Int = 2, noPress: Set<String> = []) {
        begin(name, tab: tab, url: url)
        self.noPress = noPress
        for b in prefix { move(b) }
        if prefix.last == .select { sleep(2) }

        var rowsWalked = 0
        for r in 0..<rows {
            var ns = nodes()
            guard var f = focused(ns) else {
                record("focus", "nothing has focus in row \(r + 1)", at: "row \(r + 1)")
                break
            }
            if f.inBar && r > 0 {
                record("focus", "going down from row \(r) jumped to the tab bar", at: "row \(r + 1)", nodes: [f])
                break
            }
            rowsWalked += 1
            shot("row \(r + 1)")
            check(ns, at: "row \(r + 1)")
            var cards = 0
            maybePress(f, cardsPressed: &cards, cardsPerRow: cardsPerRow, at: "row \(r + 1) item 1")
            for k in 0..<perRow {
                let prev = f.sig
                move(.right)
                ns = nodes()
                guard let g = focused(ns) else { break }
                if g.sig == prev {
                    path.removeLast()
                    break
                }
                if g.inBar {
                    record("focus", "moving right in row \(r + 1) jumped to the tab bar", at: "row \(r + 1)", nodes: [g])
                    move(.down)
                    break
                }
                f = g
                check(ns, at: "row \(r + 1) item \(k + 2)")
                maybePress(f, cardsPressed: &cards, cardsPerRow: cardsPerRow, at: "row \(r + 1) item \(k + 2)")
            }
            let rowEnd = focused(nodes())?.sig ?? f.sig
            move(.down)
            let next = focused(nodes())
            if next == nil || next?.sig == rowEnd {
                path.removeLast()
                break
            }
        }
        if rowsWalked == 0 { record("focus", "no row could be reached", at: "start") }

        finish(["rows": rowsWalked])
    }

    private func finish(_ extra: [String: Any] = [:]) {
        var report: [String: Any] = ["screen": screen, "findings": findings, "presses": presses, "noopRows": noopRows]
        report.merge(extra) { a, _ in a }
        if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) {
            let a = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
            a.name = "\(screen) sweep.json"
            a.lifetime = .keepAlways
            add(a)
        }
        app.terminate()
    }

    private func begin(_ name: String, tab: String, url: String? = nil) {
        screen = name
        launchTab = tab
        launchURL = url
        path = []
        findings = []
        presses = []
        seen = []
        pressedLabels = []
        start()
    }

    /// Sign out, for real, last: the dialog, its Sign Out, then the Me tab must offer Sign In.
    func sweepSignOut() {
        begin("sign out", tab: "account")
        noPress = []
        move(.down)
        for _ in 0..<3 {
            if focused(nodes())?.label.lowercased().contains("sign out") == true { break }
            move(.right)
        }
        guard let f = focused(nodes()), f.label.lowercased().contains("sign out") else {
            record("focus", "couldn't reach Sign Out on Me", at: "start")
            finish()
            return
        }
        remote.press(.select)
        sleep(2)
        shot("sign out dialog")
        check(nodes(), at: "sign out dialog")
        var confirmed = false
        // The dialog's buttons may be side by side (Cancel | Sign Out) or stacked.
        for b in [XCUIRemote.Button.right, .right, .down, .down, .left, .left, .left] {
            if let g = focused(nodes()), g.label.lowercased().contains("sign out"), abs(g.frame.midY - f.frame.midY) > 20 || abs(g.frame.midX - f.frame.midX) > 20 {
                remote.press(.select)
                confirmed = true
                break
            }
            remote.press(b)
            usleep(600_000)
        }
        sleep(5)
        guard app.state == .runningForeground else {
            record("crash", "signing out closed the app", at: "confirm")
            finish()
            return
        }
        let ns = nodes()
        shot("signed out")
        check(ns, at: "signed out")
        let signIn = ns.contains { $0.label.lowercased().contains("sign in") }
        presses.append(["label": "Sign Out › Sign Out", "step": "confirm", "result": confirmed ? (signIn ? "signed out" : "no Sign In after") : "confirm not found"])
        if !confirmed { record("focus", "couldn't find the dialog's Sign Out", at: "confirm") }
        else if !signIn { record("back", "after signing out, Me doesn't offer Sign In", at: "confirm") }
        TestAccount.forget()
        finish()
    }

    /// The tab bar on its own: every tab visible and reachable, each one's screen checked.
    func sweepTabBar() {
        begin("tab bar", tab: "home")
        move(.up, 2)
        move(.left, 8)
        var last = ""
        for i in 0..<9 {
            let ns = nodes()
            guard let f = focused(ns) else { break }
            if f.sig == last { break }
            last = f.sig
            sleep(2)
            shot("tab \(i + 1) \(f.label)")
            check(nodes(), at: "tab \(f.label)")
            move(.right)
        }
        finish()
    }

    /// Explore's section switch: each chip pressed in turn, the screen checked after each.
    func sweepSwitch(_ name: String, tab: String, prefix: [XCUIRemote.Button], chips: Int) {
        begin(name, tab: tab)
        for b in prefix { move(b) }
        move(.left, chips)
        for i in 0..<chips {
            guard let f = focused(nodes()) else { break }
            remote.press(.select)
            sleep(4)
            if app.state != .runningForeground {
                record("crash", "pressing “\(f.label)” closed the app", at: "chip \(i + 1)", nodes: [f])
                break
            }
            let ns = nodes()
            presses.append(["label": f.label, "step": "chip \(i + 1)", "result": focused(ns)?.key == f.key ? "in place" : "focus moved"])
            shot("chip \(f.label)")
            check(ns, at: "after chip \(f.label)")
            // (what's below each section is walked by its own sweep; going back up from there
            // could land on the tab bar and change tabs)
            move(.right)
        }
        finish()
    }
}

/// Home, Watch, Search and the tab bar.
final class SweepMainTests: SweepCase {
    func testTabBar() { sweepTabBar() }
    func testHome() { sweep("home", tab: "home", rows: 16) }
    func testWatch() { sweep("watch", tab: "watch") }
    func testSearch() { sweep("search", tab: "search", rows: 8, perRow: 6, cardsPerRow: 1) }
}

/// Explore: its switch, Browse, Trending, Channels and Night Gallery.
final class SweepExploreTests: SweepCase {
    private let sections: Set<String> = ["Browse", "Trending", "Channels", "Night Gallery"]
    func testSwitch() { sweepSwitch("explore switch", tab: "discover", prefix: [.down], chips: 4) }
    func testBrowse() { sweep("browse", tab: "discover", prefix: [.down, .down], noPress: sections) }
    func testTrending() { sweep("trending", tab: "trending", prefix: [.down, .down], rows: 16, noPress: sections) }
    func testChannels() { sweep("channels", tab: "channels", prefix: [.down, .down], rows: 12, perRow: 4, cardsPerRow: 3, noPress: sections) }
    func testNightGallery() { sweep("night gallery", tab: "nightGallery", prefix: [.down, .down], rows: 6, noPress: sections) }
}

/// Library, Inbox and each section of Me.
final class SweepYouTests: SweepCase {
    private let meSections: Set<String> = ["Soundtrack", "Playback", "About"]
    func testLibrary() { sweep("library", tab: "library") }
    // Inbox: each segment's list on its own (pressing a segment swaps the list below it, so
    // one walk only ever saw one list). Focus first lands mid-row: go to an edge, then over.
    func testInboxNotifications() { sweep("inbox notifications", tab: "inbox", prefix: [.down, .left, .left, .select, .down], rows: 10) }
    func testInboxMessages() { sweep("inbox messages", tab: "inbox", prefix: [.down, .left, .left, .right, .select, .down], rows: 10) }
    func testInboxRequests() { sweep("inbox requests", tab: "inbox", prefix: [.down, .right, .right, .select, .down], rows: 10) }
    func testMeSoundtrack() { sweep("me soundtrack", tab: "account", prefix: [.down, .down, .left, .left, .left, .select, .up], noPress: meSections) }
    func testMeSwitch() { sweepSwitch("me switch", tab: "account", prefix: [.down, .down], chips: 3) }
    func testMePlayback() { sweep("me playback", tab: "account", prefix: [.down, .down, .left, .left, .left, .right, .select, .down], noPress: meSections) }
    func testMeAbout() { sweep("me about", tab: "account", prefix: [.down, .down, .left, .left, .left, .right, .right, .select, .down], noPress: meSections) }
    /// Tests run in name order: this one is last on purpose.
    func testZzSignOutLast() { sweepSignOut() }
}

/// A post, a channel page and the player.
final class SweepDetailTests: SweepCase {
    func testPost() { sweep("post", tab: "home", url: "nyxframe://media/8133", prefix: [], rows: 16) }
    func testChannelPage() { sweep("channel page", tab: "home", url: "nyxframe://u/Voxelise", prefix: [], rows: 10) }
    func testPlayer() {
        sweep("player", tab: "home", url: "nyxframe://media/8133?t=60", prefix: [.select], rows: 4, perRow: 6, cardsPerRow: 0)
    }
}
