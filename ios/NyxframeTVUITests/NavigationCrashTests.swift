import XCTest

/// Drives the Apple TV app with the Siri Remote in the simulator: open a
/// post, move down to "More like this", select a card, and check the app is
/// still running (a crash here was seen on a real Apple TV, 2026-12-20).
/// Screenshots of each step are attached to the result.
final class NavigationCrashTests: XCTestCase {
    private let remote = XCUIRemote.shared
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = true
        app = XCUIApplication()
        app.launch()
        // Splash, origin lookup and the first page.
        sleep(12)
    }

    private func shot(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    private func focusedLabel() -> String {
        let f = app.descendants(matching: .any).element(matching: NSPredicate(format: "hasFocus == true"))
        return f.exists ? "\(f.elementType.rawValue)|\(f.label)|\(f.frame)" : ""
    }

    /// Presses down until focus stops moving (the last row: "More like this").
    private func moveToBottom(max: Int = 40) {
        var last = focusedLabel()
        var still = 0
        for _ in 0..<max {
            remote.press(.down)
            usleep(700_000)
            let now = focusedLabel()
            if now == last { still += 1; if still >= 2 { break } } else { still = 0 }
            last = now
        }
    }

    private func assertAlive(_ step: String) {
        XCTAssertEqual(app.state, .runningForeground, "app stopped after: \(step)")
    }

    func testMoreLikeThisFromDeepLink() {
        app.open(URL(string: "nyxframe://media/8133")!)
        sleep(8)
        shot("1 post 8133")
        moveToBottom()
        shot("2 more like this")
        remote.press(.right)
        usleep(600_000)
        remote.press(.select)
        sleep(8)
        shot("3 after selecting a card")
        assertAlive("selecting a More like this card (deep link)")
        // And once more from the second post.
        moveToBottom()
        remote.press(.select)
        sleep(8)
        shot("4 third post")
        assertAlive("selecting a More like this card twice")
    }

    func testMoreLikeThisFromHome() {
        shot("1 home")
        remote.press(.down)
        usleep(800_000)
        remote.press(.select)
        sleep(8)
        shot("2 post from home")
        assertAlive("opening a card on Home")
        moveToBottom()
        shot("3 more like this")
        remote.press(.right)
        usleep(600_000)
        remote.press(.select)
        sleep(8)
        shot("4 after selecting a card")
        assertAlive("selecting a More like this card (from Home)")
    }
}
