import AppKit
import Vision
import XCTest

final class NekoraUITests: XCTestCase {
    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    private func launch(_ repositories: [URL] = [], language: String = "en-US") throws -> XCUIApplication {
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NEKORA_APP_PATH"],
                                 "Launch the UI tests with sh e2e/run.sh")
        let app = XCUIApplication(url: URL(fileURLWithPath: path))
        app.launchArguments = ["--no-session", "-AppleLanguages", "(\(language))"] + repositories.map(\.path)
        app.launchEnvironment["GIT_CONFIG_NOSYSTEM"] = "1"
        app.launchEnvironment["GIT_CONFIG_GLOBAL"] = "/dev/null"
        app.launch()
        addTeardownBlock {
            if self.testRun?.hasSucceeded == false {
                let panel = app.windows["open-panel"]
                let window = panel.exists ? panel : app.windows["Nekora"]
                if window.exists { self.add(XCTAttachment(screenshot: window.screenshot())) }
            }
            app.terminate()
        }

        XCTAssertTrue(app.windows["Nekora"].waitForExistence(timeout: 10))
        for _ in repositories {
            trustRepository(in: app, language: language)
        }
        return app
    }

    private func trustRepository(in app: XCUIApplication, language: String = "en-US") {
        let sheet = app.windows["Nekora"].sheets.element
        let button = sheet.buttons[language == "ja-JP" ? "信頼して開く" : "Trust and Open"]
        XCTAssertTrue(button.waitForExistence(timeout: 10))
        button.click()
    }

    func testDoubleClickTabBarBackgroundZoomsAndRestoresWindow() throws {
        let app = try launch()
        let window = app.windows["Nekora"]
        let screen = try XCTUnwrap(NSScreen.main)
        let original = window.frame
        try XCTSkipIf(original.width >= screen.visibleFrame.width && original.height >= screen.visibleFrame.height,
                      "The window already fills the display")

        func doubleClickHeader(at x: CGFloat) {
            window.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: 22)).doubleClick()
        }

        doubleClickHeader(at: 108) // Home button
        XCTAssertEqual(window.frame, original)
        doubleClickHeader(at: 650) // After the add button
        XCTAssertEqual(window.frame.size, screen.visibleFrame.size)
        doubleClickHeader(at: 180) // Between Home and the tab strip
        XCTAssertEqual(window.frame, original)
    }

    func testOpenAndCancelRepositoryPicker() throws {
        let app = try launch(language: "ja-JP")
        let window = app.windows["Nekora"]
        app.typeKey("o", modifierFlags: .command)
        let panel = app.windows["open-panel"]
        let openButton = panel.buttons["Gitリポジトリを開く"]
        XCTAssertTrue(openButton.waitForExistence(timeout: 10))
        panel.typeKey(.escape, modifierFlags: [])
        let dismissed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"),
                                                  object: panel)
        XCTAssertEqual(XCTWaiter.wait(for: [dismissed], timeout: 10), .completed)
        XCTAssertTrue(window.exists)
    }

    func testUnsupportedLanguageUsesEnglish() throws {
        let app = try launch(language: "fr-FR")
        app.typeKey("o", modifierFlags: .command)
        let panel = app.windows["open-panel"]
        XCTAssertTrue(panel.buttons["Open Git Repository"].waitForExistence(timeout: 10))
        panel.typeKey(.escape, modifierFlags: [])
        let dismissed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"),
                                                  object: panel)
        XCTAssertEqual(XCTWaiter.wait(for: [dismissed], timeout: 10), .completed)
        app.typeKey(",", modifierFlags: .command)
        XCTAssertTrue(app.windows["Nekora Settings"].waitForExistence(timeout: 10))
    }

    @discardableResult
    private func git(_ directory: URL, _ arguments: String...) throws -> String {
        try git(directory, arguments)
    }

    private func git(_ directory: URL, _ arguments: [String], input: Data? = nil) throws -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: try XCTUnwrap(ProcessInfo.processInfo.environment["NEKORA_GIT_PATH"]))
        process.arguments = ["-C", directory.path] + arguments
        process.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"]
        let output = Pipe()
        let stdin = input.map { _ in Pipe() }
        process.standardOutput = output
        process.standardInput = stdin
        try process.run()
        if let input, let stdin {
            try stdin.fileHandleForWriting.write(contentsOf: input)
            try stdin.fileHandleForWriting.close()
        }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments)")
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .newlines)
    }

    private func temporaryDirectory() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        addTeardownBlock { try FileManager.default.removeItem(at: directory) }
        return directory
    }

    private func repository() throws -> URL {
        let directory = try temporaryDirectory()
        try git(directory, "init", "-b", "main")
        try git(directory, "config", "core.hooksPath", "/dev/null")
        try git(directory, "config", "user.name", "Nekora Test")
        try git(directory, "config", "user.email", "test@example.invalid")
        try git(directory, "commit", "--allow-empty", "-m", "Copper Orchard")
        try git(directory, "commit", "--allow-empty", "-m", "Silver Meadow")
        return directory
    }

    private func repositoryWithLongHistory() throws -> URL {
        let directory = try repository()
        try git(directory, "commit", "--allow-empty", "-m", "Ancient Cedar")
        let base = try git(directory, "rev-parse", "HEAD")
        let baseTimestamp = try XCTUnwrap(Int(try git(directory, "show", "-s", "--format=%ct", "HEAD")))

        var stream = ""
        for index in 1...520 {
            let subject = switch index {
            case 21: "Boundary Birch"
            case 520: "Summit Pine"
            default: "History Entry \(index)"
            }
            stream += "commit refs/heads/main\n"
            stream += "committer Nekora Test <test@example.invalid> \(baseTimestamp + index) +0000\n"
            stream += "data \(subject.utf8.count)\n\(subject)\n"
            if index == 1 { stream += "from \(base)\n" }
            stream += "\n"
        }
        _ = try git(directory, ["fast-import", "--quiet"], input: Data(stream.utf8))
        XCTAssertEqual(try git(directory, "show", "-s", "--format=%s", "HEAD~499"), "Boundary Birch")
        XCTAssertEqual(try git(directory, "show", "-s", "--format=%s", "HEAD~520"), "Ancient Cedar")
        return directory
    }

    private func labels(in window: XCUIElement, languages: [String] = ["en-US"]) throws -> [VNRecognizedText] {
        let image = try XCTUnwrap(NSBitmapImageRep(data: window.screenshot().pngRepresentation)?.cgImage)
        let request = VNRecognizeTextRequest()
        request.revision = VNRecognizeTextRequestRevision3
        request.recognitionLevel = .accurate
        request.recognitionLanguages = languages
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return (request.results ?? []).compactMap { $0.topCandidates(1).first }
    }

    // GPUI 0.2.2 exposes only the title bar to XCUITest. Read the actual window
    // to check which fixture commits are visible after a keyboard action.
    private func expectText(_ window: XCUIElement, showing subject: String, hiding other: String? = nil,
                               file: StaticString = #filePath, line: UInt = #line) throws {
        var text = ""
        let deadline = Date().addingTimeInterval(15)
        repeat {
            text = try labels(in: window).map(\.string).joined(separator: "\n")
            if text.contains(subject) && (other.map { !text.contains($0) } ?? true) { return }
        } while Date() < deadline
        XCTFail("Expected visible text \(subject), hidden text \(other ?? "(none)"). Recognized: \(text)", file: file, line: line)
    }

    func testHistorySearchAndRefresh() throws {
        let repo = try repository()
        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectText(window, showing: "Copper Orchard")
        app.typeKey("f", modifierFlags: .command)
        app.typeText("Silver")
        try expectText(window, showing: "Silver Meadow", hiding: "Copper Orchard")
        app.typeKey("a", modifierFlags: .command)
        app.typeKey(.delete, modifierFlags: [])
        try expectText(window, showing: "Copper Orchard")
        try git(repo, "commit", "--allow-empty", "-m", "Amber Beacon")
        app.typeKey("r", modifierFlags: .command)
        try expectText(window, showing: "Amber Beacon")
    }

    func testScrollingLoadsOlderHistory() throws {
        let repo = try repositoryWithLongHistory()
        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectText(window, showing: "Summit Pine", hiding: "Ancient Cedar")

        let history = window.coordinate(withNormalizedOffset: CGVector(dx: 0.48, dy: 0.5))
        // A single wheel gesture can reach the oldest row on a small display.
        for _ in 0..<4 {
            history.scroll(byDeltaX: 0, deltaY: -20_000)
            if try labels(in: window).contains(where: { $0.string.contains("Ancient Cedar") }) { break }
        }
        try expectText(window, showing: "Ancient Cedar")
    }

    func testSearchFindsUnloadedCommit() throws {
        let repo = try repositoryWithLongHistory()
        let oldestID = try git(repo, "rev-parse", "HEAD~520")
        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectText(window, showing: "Summit Pine", hiding: "Ancient Cedar")

        app.typeKey("f", modifierFlags: .command)
        app.typeText("Ancient Ce")
        try expectText(window, showing: "Ancient Cedar", hiding: "Boundary Birch")

        app.typeKey("a", modifierFlags: .command)
        app.typeKey(.delete, modifierFlags: [])
        try expectText(window, showing: "Summit Pine", hiding: "Ancient Cedar")
        app.typeText(String(oldestID.prefix(12)))
        try expectText(window, showing: "Ancient Cedar", hiding: "Boundary Birch")
    }

    func testChooseRepositoryAndReturnHome() throws {
        let repo = try repository()
        let app = try launch()
        let window = app.windows["Nekora"]
        app.typeKey("o", modifierFlags: .command)
        let choose = app.windows["open-panel"].buttons["OKButton"]
        XCTAssertTrue(choose.waitForExistence(timeout: 10))
        app.typeKey("g", modifierFlags: [.command, .shift])
        app.typeText(repo.path)
        app.typeKey(.return, modifierFlags: [])
        choose.click()
        trustRepository(in: app)
        try expectText(window, showing: "Copper Orchard")
        app.typeKey("1", modifierFlags: .command)
        try expectText(window, showing: "Silver Meadow", hiding: "Copper Orchard")
    }

    private func clickLabel(_ title: String, in window: XCUIElement, languages: [String] = ["en-US"]) throws {
        // A tooltip from the previous click can cover the next control.
        window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.02)).hover()
        let deadline = Date().addingTimeInterval(15)
        repeat {
            // When the Stash sidebar section is also visible, the toolbar is above it.
            var matches: [CGRect] = []
            for label in try labels(in: window, languages: languages) {
                guard let range = label.string.range(of: title),
                      let box = try label.boundingBox(for: range) else { continue }
                matches.append(box.boundingBox)
            }
            if let box = matches.max(by: { $0.midY < $1.midY }) {
                // Window screenshots are clipped to the screen, while XCTest
                // coordinates include the off-screen part of the window.
                let frame = window.frame
                let visible = frame.intersection(CGDisplayBounds(CGMainDisplayID()))
                let offset = CGVector(dx: visible.minX - frame.minX + box.midX * visible.width,
                                      dy: visible.minY - frame.minY + (1 - box.midY) * visible.height)
                window.coordinate(withNormalizedOffset: .zero).withOffset(offset).click()
                return
            }
        } while Date() < deadline
        XCTFail("Visible label missing: \(title)")
    }

    func testStashAndPopRestoreWorkingFile() throws {
        let repo = try repository()
        let file = repo.appendingPathComponent("work-note.txt")
        try Data("Work in progress".utf8).write(to: file)
        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectText(window, showing: "work-note.txt")
        try clickLabel("Stash", in: window)
        let removed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            !FileManager.default.fileExists(atPath: file.path)
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [removed], timeout: 10), .completed)
        XCTAssertFalse(try git(repo, "stash", "list").isEmpty)
        try expectText(window, showing: "On main:", hiding: "work-note.txt")
        try clickLabel("Pop", in: window)
        let restored = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            (try? Data(contentsOf: file)) == Data("Work in progress".utf8)
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [restored], timeout: 10), .completed)
        XCTAssertEqual(try git(repo, "stash", "list"), "")
    }

    private func expectGit(_ repo: URL, _ arguments: [String], equals value: String,
                           file: StaticString = #filePath, line: UInt = #line) {
        let changed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            (try? self.git(repo, arguments)) == value
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [changed], timeout: 10), .completed,
                       "git \(arguments) should return \(value)", file: file, line: line)
    }

    func testStageAndCommitWorkingFile() throws {
        let repo = try repository()
        let file = repo.appendingPathComponent("work-note.txt")
        try Data("Committed content".utf8).write(to: file)
        let app = try launch([repo], language: "ja-JP")
        let window = app.windows["Nekora"]
        let japanese = ["ja-JP", "en-US"]
        try expectText(window, showing: "work-note.txt")
        try clickLabel("すべてステージ", in: window, languages: japanese)
        expectGit(repo, ["diff", "--cached", "--name-only"], equals: "work-note.txt")
        try clickLabel("変更内容を入力", in: window, languages: japanese)
        app.typeText("Spring Garden")
        app.typeKey(.tab, modifierFlags: [])
        try clickLabel("ステージした変更をコミット", in: window, languages: japanese)
        expectGit(repo, ["log", "-1", "--format=%s"], equals: "Spring Garden")
        try expectText(window, showing: "Spring Garden")
        XCTAssertEqual(try git(repo, "show", "HEAD:work-note.txt"), "Committed content")
    }

    func testFetchPullAndPush() throws {
        let repo = try repository()
        let bare = try temporaryDirectory()
        let peer = try temporaryDirectory()
        try git(bare, "init", "--bare", "-b", "main")
        try git(repo, "remote", "add", "origin", bare.path)
        try git(repo, "push", "-u", "origin", "main")
        try git(peer, "clone", bare.path, ".")
        try git(peer, "-c", "user.name=Peer", "-c", "user.email=test@example.invalid",
                "commit", "--allow-empty", "-m", "Remote Forest")
        try git(peer, "push")

        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectText(window, showing: "Copper Orchard")
        try clickLabel("Fetch", in: window)
        expectGit(repo, ["log", "-1", "--format=%s", "origin/main"], equals: "Remote Forest")
        XCTAssertEqual(try git(repo, "log", "-1", "--format=%s"), "Silver Meadow")
        try expectText(window, showing: "Remote Forest")
        try clickLabel("Pull", in: window)
        expectGit(repo, ["log", "-1", "--format=%s"], equals: "Remote Forest")

        try git(repo, "commit", "--allow-empty", "-m", "Local River")
        app.typeKey("r", modifierFlags: .command)
        try expectText(window, showing: "Local River")
        try clickLabel("Push", in: window)
        expectGit(bare, ["log", "-1", "--format=%s", "main"], equals: "Local River")
    }
}
