import AppKit
import Vision
import XCTest

final class NekoraUITests: XCTestCase {
    private func launch(_ repositories: [URL] = []) throws -> XCUIApplication {
        continueAfterFailure = false
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NEKORA_APP_PATH"],
                                 "Launch the UI tests with sh e2e/run.sh")
        let app = XCUIApplication(url: URL(fileURLWithPath: path))
        app.launchArguments = ["--no-session"] + repositories.map(\.path)
        app.launchEnvironment["GIT_CONFIG_NOSYSTEM"] = "1"
        app.launchEnvironment["GIT_CONFIG_GLOBAL"] = "/dev/null"
        app.launch()
        addTeardownBlock {
            if self.testRun?.hasSucceeded == false {
                self.add(XCTAttachment(screenshot: app.screenshot()))
            }
            app.terminate()
        }

        XCTAssertTrue(app.windows["Nekora"].waitForExistence(timeout: 10))
        return app
    }

    func testOpenAndCancelRepositoryPicker() throws {
        let app = try launch()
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

    private func git(_ directory: URL, _ arguments: String...) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: try XCTUnwrap(ProcessInfo.processInfo.environment["NEKORA_GIT_PATH"]))
        process.arguments = ["-C", directory.path, "-c", "user.name=Nekora Test",
                             "-c", "user.email=test@example.invalid", "-c", "core.hooksPath=/dev/null"] + arguments
        process.environment = ["PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"]
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "git \(arguments)")
    }

    private func repository() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        addTeardownBlock { try FileManager.default.removeItem(at: directory) }
        try git(directory, "init", "-b", "main")
        try git(directory, "commit", "--allow-empty", "-m", "Copper Orchard")
        try git(directory, "commit", "--allow-empty", "-m", "Silver Meadow")
        return directory
    }

    // GPUI 0.2.2 exposes only the title bar to XCUITest. Read the actual window
    // to check which fixture commits are visible after a keyboard action.
    private func expectHistory(_ window: XCUIElement, showing subject: String, hiding other: String? = nil,
                               file: StaticString = #filePath, line: UInt = #line) throws {
        var text = ""
        let deadline = Date().addingTimeInterval(15)
        repeat {
            let image = try XCTUnwrap(NSBitmapImageRep(data: window.screenshot().pngRepresentation)?.cgImage)
            let request = VNRecognizeTextRequest()
            request.revision = VNRecognizeTextRequestRevision3
            request.recognitionLevel = .accurate
            request.recognitionLanguages = ["en-US"]
            request.usesLanguageCorrection = false
            try VNImageRequestHandler(cgImage: image).perform([request])
            text = (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }.joined(separator: "\n")
            if text.contains(subject) && (other.map { !text.contains($0) } ?? true) { return }
        } while Date() < deadline
        XCTFail("Expected visible commit \(subject), hidden commit \(other ?? "(none)"). Recognized: \(text)", file: file, line: line)
    }

    func testHistorySearchAndRefresh() throws {
        continueAfterFailure = false
        let repo = try repository()
        let app = try launch([repo])
        let window = app.windows["Nekora"]
        try expectHistory(window, showing: "Copper Orchard")
        app.typeKey("f", modifierFlags: .command)
        app.typeText("Silver")
        try expectHistory(window, showing: "Silver Meadow", hiding: "Copper Orchard")
        app.typeKey("a", modifierFlags: .command)
        app.typeKey(.delete, modifierFlags: [])
        try expectHistory(window, showing: "Copper Orchard")
        try git(repo, "commit", "--allow-empty", "-m", "Amber Beacon")
        app.typeKey("r", modifierFlags: .command)
        try expectHistory(window, showing: "Amber Beacon")
    }

    func testChooseRepositoryAndReturnHome() throws {
        continueAfterFailure = false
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
        try expectHistory(window, showing: "Copper Orchard")
        app.typeKey("1", modifierFlags: .command)
        try expectHistory(window, showing: "Silver Meadow", hiding: "Copper Orchard")
    }
}
