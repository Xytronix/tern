import XCTest

/// One real touch on the running simulator, named by the TOUCH variable:
/// `tap X Y` in points, `alert LABEL`, `home`, `front`, `tree`.
final class Touch: XCTestCase {
	func testTouch() throws {
		let words = (ProcessInfo.processInfo.environment["TOUCH"] ?? "tree").components(separatedBy: " ")
		let app = XCUIApplication(bundleIdentifier: "so.stencil.tern")
		let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
		switch words[0] {
		case "tap":
			app.coordinate(withNormalizedOffset: .zero)
				.withOffset(CGVector(dx: Double(words[1])!, dy: Double(words[2])!)).tap()
		case "alert":
			let label = words.dropFirst().joined(separator: " ")
			let button = springboard.alerts.buttons[label]
			XCTAssertTrue(button.waitForExistence(timeout: 15), springboard.alerts.debugDescription)
			print("ALERT " + springboard.alerts.firstMatch.label)
			button.tap()
		case "home": XCUIDevice.shared.press(.home)
		case "front": app.activate()
		default: print("TREE " + app.debugDescription)
		}
	}
}
