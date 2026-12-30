//! How long a window that opened behind the others needs frames out of sight.

use std::cell::Cell;

/// The start of a window that may have opened behind the others
/// ([`WindowOptions::behind`](crate::WindowOptions::behind)).
///
/// Its frames run out of sight until it was seen with its launch finished.
/// Neither alone will do: a window seen while it starts may be covered again
/// before its first frame, and an app may do launch work in the frames after
/// that one, which out of sight only come this way.
pub struct Behind {
	/// It opened behind the others and still starts.
	starting: Cell<bool>,
	/// Its launch finished: the first frame presented.
	launched: Cell<bool>,
}

impl Behind {
	pub const fn new(behind: bool) -> Self {
		Self { starting: Cell::new(behind), launched: Cell::new(false) }
	}

	/// Whether the window needs its frames out of sight too.
	pub const fn starting(&self) -> bool {
		self.starting.get()
	}

	/// The launch finished, with the window in sight when `visible`. Whether
	/// that ended the start.
	pub fn launched(&self, visible: bool) -> bool {
		self.launched.set(true);
		visible && self.seen()
	}

	/// The window is in sight. Whether that ended the start.
	pub const fn seen(&self) -> bool {
		self.launched.get() && self.starting.replace(false)
	}
}

#[cfg(test)]
mod tests {
	use super::Behind;

	#[test]
	fn a_window_that_opened_behind_needs_frames_out_of_sight_until_seen_launched() {
		let covered = Behind::new(true);
		assert!(!covered.launched(false));
		assert!(covered.starting(), "launch work may follow the first frame");
		assert!(covered.seen());
		assert!(!covered.starting(), "from now on like any window");
		assert!(!covered.seen(), "ends once");

		let glimpsed = Behind::new(true);
		assert!(!glimpsed.seen());
		assert!(glimpsed.starting(), "seen, then covered before its first frame");
		assert!(glimpsed.launched(true));
		assert!(!glimpsed.starting());

		let front = Behind::new(false);
		assert!(!front.starting());
		assert!(!front.launched(true) && !front.seen());
	}
}
