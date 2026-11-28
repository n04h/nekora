import XCTest

final class NekoraUITests: XCTestCase {
    func testOpenAndCancelRepositoryPicker() throws {
        continueAfterFailure = false
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["NEKORA_APP_PATH"],
                                 "Launch the UI tests with sh e2e/run.sh")
        let app = XCUIApplication(url: URL(fileURLWithPath: path))
        app.launchArguments = ["--no-session"]
        app.launch()
        addTeardownBlock {
            if self.testRun?.hasSucceeded == false {
                self.add(XCTAttachment(screenshot: app.screenshot()))
            }
            app.terminate()
        }

        let window = app.windows["Nekora"]
        XCTAssertTrue(window.waitForExistence(timeout: 10))
        app.typeKey("o", modifierFlags: .command)
        let openButton = app.buttons["Gitリポジトリを開く"]
        XCTAssertTrue(openButton.waitForExistence(timeout: 10))
        app.typeKey(.escape, modifierFlags: [])
        let dismissed = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"),
                                                  object: openButton)
        XCTAssertEqual(XCTWaiter.wait(for: [dismissed], timeout: 5), .completed)
        XCTAssertTrue(window.exists)
    }
}
