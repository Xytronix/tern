//! A phone's half of the pushes its host made to it: which stand
//! ([`Request::Pushes`]) and which its user dealt with
//! ([`Request::PushSeen`]).

use stencil_term::OutputPoint;

use super::{Client, Request, wire};

impl Client {
	/// Follows which pushes of grant `grant` stand ([`Request::Pushes`]):
	/// they arrive as [`Update::Pushes`](super::Update::Pushes). Asked once
	/// per grant; a link that reconnects asks again by itself. Nothing is sent
	/// to a daemon older than [`wire::PUSHES_LEVEL`].
	pub fn follow_pushes(&self, grant: &str) {
		if self.shared.level() < wire::PUSHES_LEVEL {
			return;
		}
		{
			let asked = &mut self.shared.session.lock().pushes;
			if asked.as_deref() == Some(grant) {
				return;
			}
			*asked = Some(grant.to_owned());
		}
		self
			.shared
			.send(&Request::Pushes { grant: grant.to_owned() });
	}

	/// Tells the host its user dealt with push `seq` of grant `grant` about
	/// pane `pane` ([`Request::PushSeen`]). Nothing is sent to a daemon older
	/// than [`wire::PUSHES_LEVEL`].
	pub fn push_seen(&self, grant: &str, pane: u64, seq: u64) {
		if self.shared.level() >= wire::PUSHES_LEVEL {
			self
				.shared
				.send(&Request::PushSeen { grant: grant.to_owned(), pane, seq });
		}
	}

	/// How much of its output the screen sleeping pane `pane` shows holds;
	/// `None` for one that is awake.
	pub(crate) fn asleep_at(&self, pane: u64) -> Option<OutputPoint> {
		self.shared.panes.lock().pull.asleep_at(pane)
	}
}

#[cfg(all(test, desktop))]
mod tests {
	use super::{super::recording, *};

	#[test]
	fn a_reconnected_link_asks_again_which_pushes_stand_but_never_an_older_host() {
		let ask = || Request::Pushes { grant: String::from("g2") };
		let seen = Request::PushSeen { grant: String::from("g2"), pane: 7, seq: 9 };
		for (level, first, again) in [
			(wire::PUSHES_LEVEL, vec![ask(), seen], vec![ask()]),
			(wire::PUSHES_LEVEL - 1, vec![], vec![]),
		] {
			let (client, sent) = recording(level, None);
			let told = || std::mem::take(&mut *sent.lock());
			told();
			client.follow_pushes("g2");
			client.follow_pushes("g2");
			client.push_seen("g2", 7, 9);
			assert_eq!(told(), first, "level {level}");
			client.shared.reconnected();
			assert_eq!(told(), again, "level {level}");
		}
	}
}
