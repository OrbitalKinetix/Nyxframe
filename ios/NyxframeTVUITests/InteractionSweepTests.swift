import UIKit
import XCTest

/// Drives every Apple TV screen with the remote the way a person would: down every row,
/// right along every row, a press on each button and on the first cards of a row, then Back.
/// Records, per screen:
///   crash      the app closed after a press or Back
///   error      a press led to an error screen ("Couldn't load", "Something went wrong")
///   back       Back didn't return to the screen the press came from
///   focus      focus jumped to the tab bar, got stuck, or wasn't restored after Back
///   noop       a card press that changed nothing
///   overlap    two pieces of text / buttons drawn over each other (frames from the
///              accessibility tree; rank numerals over their tiles and content scrolled
///              under the bars don't count)
///   tabbar     a tab bar item cut off by the bar
/// Each finding has a small screenshot; every screen also gets one per row. The findings and
/// what each press did are attached as "<screen> sweep.json".
///
/// Not part of the normal UI check (skipped there): run with the "tvOS UI sweep" workflow.
/// Presses that change the preview account on the server (follow, like, sign out, delete,
/// block, comment, save, party ...) are left out.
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
    private var pressedLabels = Set<String>()
    private var shotCount = 0
    private var noPress = Set<String>()

    private static let screenRect = CGRect(x: 0, y: 0, width: 1920, height: 1080)
    private static let deny = [
        "sign out", "sign in", "delete", "remove", "block", "mute", "report", "restrict", "follow", "like",
        "subscribe", "save", "clear", "reset", "send", "repost", "join", "leave", "party", "kids", "switch",
        "ban", "approve", "reject", "hide", "mark all", "forget", "heart", "pin", "comment", "reply",
        "add to", "new collection", "create", "rename", "upload", "download", "watch later", "unlock",
        "verify", "profile pin", "log out",
    ]
    private static let errorWords = ["couldn't load", "something went wrong", "failed to", "error"]

    override func setUp() {
        continueAfterFailure = true
    }

    // MARK: - Launching

    private func start() {
        app = XCUIApplication()
        app.launchEnvironment["NYX_UI_TAB"] = launchTab
        app.launchEnvironment["NYX_UI_TOKEN"] = ProcessInfo.processInfo.environment["NYX_UI_TOKEN"] ?? ""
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
        let frame: CGRect
        let focused: Bool
        let inBar: Bool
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
        func walk(_ s: XCUIElementSnapshot, _ inBar: Bool) {
            let bar = inBar || s.elementType == .tabBar
            out.append(Node(type: s.elementType, label: s.label, frame: s.frame, focused: s.hasFocus, inBar: bar))
            for c in s.children { walk(c, bar) }
        }
        walk(snap, false)
        return out
    }

    private func focused(_ ns: [Node]) -> Node? { ns.last { $0.focused && $0.type != .application && $0.type != .window } }

    private func labels(_ ns: [Node]) -> Set<String> {
        Set(ns.filter { ($0.type == .staticText || $0.type == .button) && !$0.label.isEmpty && !$0.inBar }.map(\.label))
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

    private func isNumeral(_ s: String) -> Bool { !s.isEmpty && s.count <= 3 && s.allSatisfy(\.isNumber) }

    private func check(_ ns: [Node], at step: String) {
        let bar = ns.first { $0.type == .tabBar }?.frame
        if let bar {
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
            guard kinds.contains(n.type), n.frame.width > 4, n.frame.height > 4 else { return false }
            guard n.type == .button || !n.label.isEmpty else { return false }
            let vis = n.frame.intersection(Self.screenRect)
            return !vis.isNull && vis.width * vis.height >= 0.5 * n.frame.width * n.frame.height
        }
        for i in 0..<cands.count {
            for j in (i + 1)..<cands.count {
                let a = cands[i], b = cands[j]
                if a.frame.insetBy(dx: -3, dy: -3).contains(b.frame) || b.frame.insetBy(dx: -3, dy: -3).contains(a.frame) { continue }
                let inter = a.frame.intersection(b.frame)
                guard !inter.isNull, inter.width > 6, inter.height > 6 else { continue }
                let ratio = inter.width * inter.height / min(a.frame.width * a.frame.height, b.frame.width * b.frame.height)
                guard ratio > 0.12 else { continue }
                // Content scrolled under the tab bar / section chips is hidden by them.
                if inHeader(a) != inHeader(b) { continue }
                if !inHeader(a), !header.isNull, a.frame.intersects(header) || b.frame.intersects(header) { continue }
                // Trending's big rank numbers sit on their tiles on purpose.
                if (isNumeral(a.label) && b.type == .button) || (isNumeral(b.label) && a.type == .button) { continue }
                // The focused card grows a little over its neighbours.
                if (a.focused || b.focused) && ratio < 0.3 { continue }
                let la = a.label.isEmpty ? "(\(a.type.rawValue))" : a.label
                let lb = b.label.isEmpty ? "(\(b.type.rawValue))" : b.label
                record("overlap", "“\(la.prefix(60))” overlaps “\(lb.prefix(60))” (\(Int(ratio * 100))%)",
                       at: step, nodes: [a, b], dedupe: "\(la.prefix(40))|\(lb.prefix(40))")
            }
        }
        for n in ns where n.type == .staticText {
            let l = n.label.lowercased()
            if Self.errorWords.contains(where: { l.contains($0) }) && l.count < 120 {
                record("error", "“\(n.label)” on screen", at: step, nodes: [n], dedupe: n.label)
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
        let stayed = now.map { $0.key == f.key && abs($0.frame.midY - f.frame.midY) < 40 } ?? false
        if stayed {
            let changed = before != after
            presses.append(["label": f.label, "step": step, "result": changed ? "in place" : "nothing"])
            if !changed && f.isCard {
                record("noop", "pressing “\(f.label)” did nothing", at: step, nodes: [f])
            }
            if changed { check(afterNodes, at: "\(step), after pressing \(f.label)") }
            return
        }
        // Something opened (a page, the player, a menu or a dialog).
        shot("opened \(f.label.prefix(40))")
        check(afterNodes, at: "\(step), opened \(f.label)")
        remote.press(.menu)
        sleep(3)
        var backNodes = nodes()
        if app.state == .runningForeground, jaccard(before, labels(backNodes)) < 0.5 {
            // The player's first Back can only hide its controls.
            remote.press(.menu)
            sleep(3)
            backNodes = nodes()
        }
        guard app.state == .runningForeground else {
            presses.append(["label": f.label, "step": step, "result": "back closed the app"])
            record("crash", "Back from “\(f.label)” closed the app", at: step, nodes: [f])
            relaunch()
            return
        }
        if jaccard(before, labels(backNodes)) < 0.5 {
            presses.append(["label": f.label, "step": step, "result": "back lost"])
            record("back", "Back from “\(f.label)” didn't return to \(screen)", at: step, nodes: [f])
            relaunch()
            return
        }
        presses.append(["label": f.label, "step": step, "result": "opened"])
        if let g = focused(backNodes), g.key == f.key { return }
        let g = focused(backNodes)
        record("focus", "after Back from “\(f.label)” focus moved to “\(g?.label ?? "nothing")”",
               at: step, nodes: [f] + (g.map { [$0] } ?? []), dedupe: f.label)
        relaunch()
    }

    private func maybePress(_ f: Node, cardsPressed: inout Int, cardsPerRow: Int, at step: String) {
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
        screen = name
        launchTab = tab
        launchURL = url
        path = []
        findings = []
        presses = []
        seen = []
        pressedLabels = []
        self.noPress = noPress
        start()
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

        let report: [String: Any] = ["screen": name, "rows": rowsWalked, "findings": findings, "presses": presses]
        if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) {
            let a = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
            a.name = "\(name) sweep.json"
            a.lifetime = .keepAlways
            add(a)
        }
        app.terminate()
    }

    /// The tab bar on its own: every tab visible and reachable, each one's screen checked.
    func sweepTabBar() {
        screen = "tab bar"
        launchTab = "home"
        launchURL = nil
        path = []
        findings = []
        presses = []
        seen = []
        start()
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
        let report: [String: Any] = ["screen": screen, "findings": findings]
        if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) {
            let a = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
            a.name = "tab bar sweep.json"
            a.lifetime = .keepAlways
            add(a)
        }
        app.terminate()
    }

    /// Explore's section switch: each chip pressed in turn, the screen checked after each.
    func sweepSwitch(_ name: String, tab: String, prefix: [XCUIRemote.Button], chips: Int) {
        screen = name
        launchTab = tab
        launchURL = nil
        path = []
        findings = []
        presses = []
        seen = []
        start()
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
        let report: [String: Any] = ["screen": name, "findings": findings, "presses": presses]
        if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) {
            let a = XCTAttachment(data: data, uniformTypeIdentifier: "public.json")
            a.name = "\(name) sweep.json"
            a.lifetime = .keepAlways
            add(a)
        }
        app.terminate()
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
    func testInbox() { sweep("inbox", tab: "inbox", rows: 10) }
    func testMeSoundtrack() { sweep("me soundtrack", tab: "account", prefix: [.down, .down, .left, .left, .left, .select, .up], noPress: meSections) }
    func testMeSwitch() { sweepSwitch("me switch", tab: "account", prefix: [.down, .down], chips: 3) }
    func testMePlayback() { sweep("me playback", tab: "account", prefix: [.down, .down, .left, .left, .left, .right, .select, .down], noPress: meSections) }
    func testMeAbout() { sweep("me about", tab: "account", prefix: [.down, .down, .left, .left, .left, .right, .right, .select, .down], noPress: meSections) }
}

/// A post, a channel page and the player.
final class SweepDetailTests: SweepCase {
    func testPost() { sweep("post", tab: "home", url: "nyxframe://media/8133", prefix: [], rows: 16) }
    func testChannelPage() { sweep("channel page", tab: "home", url: "nyxframe://u/Voxelise", prefix: [], rows: 10) }
    func testPlayer() {
        sweep("player", tab: "home", url: "nyxframe://media/8133?t=60", prefix: [.select], rows: 4, perRow: 6, cardsPerRow: 0)
    }
}
