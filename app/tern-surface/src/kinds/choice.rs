//! A choice a control shows before its program answers.

/// The user's choice in a control, sent as it is made, and the one the program
/// heard before it.
#[derive(Debug)]
pub struct Choice<T> {
	/// The choice made last.
	made:  Option<T>,
	/// The one made before [`Self::batch`]: what the program heard for sure.
	heard: Option<T>,
	/// The batch the last choice was sent in ([`crate::view::State::taken`]).
	batch: u64,
}

impl<T> Default for Choice<T> {
	fn default() -> Self {
		Self { made: None, heard: None, batch: 0 }
	}
}

impl<T: PartialEq + Clone> Choice<T> {
	/// The choice made last, if the program has not replaced it.
	pub const fn get(&self) -> Option<&T> {
		self.made.as_ref()
	}

	/// The user chose `value`, sent in batch `batch`: a batch reaches the
	/// program whole or, taken back with [`Self::undo`], not at all.
	pub fn make(&mut self, value: T, batch: u64) {
		if self.batch != batch {
			self.heard = self.made.take();
			self.batch = batch;
		}
		self.made = Some(value);
	}

	/// The program's own change replaces every choice.
	pub fn clear(&mut self) {
		self.made = None;
		self.heard = None;
	}

	/// The program never heard of the choice that `is` the one dropped: the one
	/// it heard last stands again. Whether that choice stood.
	pub fn undo(&mut self, is: impl FnOnce(&T) -> bool) -> bool {
		let stood = self.made.as_ref().is_some_and(is);
		if stood {
			self.made.clone_from(&self.heard);
		}
		stood
	}
}
