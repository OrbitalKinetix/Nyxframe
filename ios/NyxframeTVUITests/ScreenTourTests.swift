import XCTest

/// Screenshots of every Apple TV screen, signed in as the preview account
/// (NYX_UI_TOKEN from the workflow), for design reviews. Each tab opens on
/// launch (NYX_UI_TAB, read by Debug builds only), then once more further
/// down the screen.
final class ScreenTourTests: XCTestCase {
    private let remote = XCUIRemote.shared

    private func shot(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    private func launch(tab: String) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["NYX_UI_TAB"] = tab
        app.launchEnvironment["NYX_UI_TOKEN"] = ProcessInfo.processInfo.environment["NYX_UI_TOKEN"] ?? ""
        app.launch()
        sleep(14)
        return app
    }

    private func down(_ times: Int) {
        for _ in 0..<times {
            remote.press(.down)
            usleep(500_000)
        }
        sleep(2)
    }

    func testEveryTab() {
        let tabs = ["home", "watch", "search", "discover", "trending", "channels", "nightGallery", "library", "inbox", "account"]
        for (i, tab) in tabs.enumerated() {
            let app = launch(tab: tab)
            shot(String(format: "%02d %@ top", i + 1, tab))
            if tab != "nightGallery" {
                remote.press(.down)
                usleep(600_000)
                down(4)
                shot(String(format: "%02d %@ lower", i + 1, tab))
            }
            app.terminate()
        }
    }

    func testPostPlayerAndChannel() {
        let app = launch(tab: "home")
        app.open(URL(string: "nyxframe://media/8133")!)
        sleep(8)
        shot("11 post top")
        down(6)
        shot("11 post comments")
        down(8)
        shot("11 post more like this")
        app.terminate()

        let app2 = launch(tab: "home")
        app2.open(URL(string: "nyxframe://media/8133?t=60")!)
        sleep(12)
        shot("12 player")
        remote.press(.select)
        sleep(2)
        shot("12 player transport bar")
        app2.terminate()

        let app3 = launch(tab: "home")
        app3.open(URL(string: "nyxframe://u/Voxelise")!)
        sleep(8)
        shot("13 channel")
        down(4)
        shot("13 channel lower")
        app3.terminate()
    }

    private func press(_ b: XCUIRemote.Button, _ times: Int = 1) {
        for _ in 0..<times {
            remote.press(b)
            usleep(700_000)
        }
        sleep(2)
    }

    /// The Prism revamp's moving parts (2026-12-21): the marquee turning on
    /// its own and under focus, the creator rings, the Top 10 tiles, the
    /// channel guide and Me's section switch.
    func testPrismDetails() {
        let home = launch(tab: "home")
        sleep(10)
        shot("20 home marquee turned by itself")
        press(.down)
        shot("20 home marquee focused")
        press(.right)
        shot("20 home marquee next panel")
        press(.down, 3)
        shot("20 home creators")
        press(.right)
        shot("20 home creator card")
        home.terminate()

        let trending = launch(tab: "trending")
        // tab bar -> section chips -> window pills -> Watch -> the top 10
        press(.down, 4)
        shot("21 trending top 10")
        press(.right, 3)
        shot("21 trending tile 4 in the spotlight")
        // through the climbing grid to the creators at the bottom (extra presses stop on the last row)
        press(.down, 16)
        shot("21 trending creators")
        trending.terminate()

        let channels = launch(tab: "channels")
        press(.down, 3)
        shot("22 channels guide")
        press(.down, 2)
        shot("22 channels guide further down")
        channels.terminate()

        let account = launch(tab: "account")
        // down lands on the section switch (About sits under Sign Out); only left/right/select
        // on the switch from here, so the tour can never reach Sign Out.
        press(.down, 2)
        press(.left, 3)
        shot("23 me switch")
        press(.right)
        press(.select)
        shot("23 me playback")
        press(.right)
        press(.select)
        shot("23 me about")
        press(.left)
        press(.select)
        press(.down, 3)
        shot("23 me playback lower")
        account.terminate()
    }
}
