import XCTest

/// Real touches on the running simulator for drive.py. One test runs for the
/// whole session, so its runner never takes the screen from Tern mid-check:
/// it answers each line N of $TOUCH_DIR/in with $TOUCH_DIR/out.N.
final class Touch: XCTestCase {
	func testTouch() throws {
		continueAfterFailure = true
		let dir = ProcessInfo.processInfo.environment["TOUCH_DIR"]!
		let app = XCUIApplication(bundleIdentifier: "so.stencil.tern")
		let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
		var done = 0
		while true {
			let text = (try? String(contentsOfFile: dir + "/in", encoding: .utf8)) ?? ""
			let lines = text.split(separator: "\n").map(String.init)
			guard lines.count > done else {
				Thread.sleep(forTimeInterval: 0.1)
				continue
			}
			let words = lines[done].components(separatedBy: " ")
			var reply = "ok"
			switch words[0] {
			case "tap":
				app.coordinate(withNormalizedOffset: .zero)
					.withOffset(CGVector(dx: Double(words[1])!, dy: Double(words[2])!)).tap()
			case "alert":
				let button = springboard.alerts.buttons[words.dropFirst().joined(separator: " ")].firstMatch
				if button.waitForExistence(timeout: 10) {
					reply = "ok " + springboard.alerts.firstMatch.label
					button.tap()
				} else {
					reply = "none"
				}
			case "home": XCUIDevice.shared.press(.home)
			case "front": app.activate()
			case "quit": return
			default: reply = "unknown"
			}
			try reply.write(toFile: "\(dir)/out.\(done)", atomically: true, encoding: .utf8)
			done += 1
		}
	}
}
