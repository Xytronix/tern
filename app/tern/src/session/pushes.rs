//! The pushes a remote host made to this phone, tied to the inbox entries
//! that tell of them.
//!
//! When the user deals with such an entry, its host hears the push's number
//! and takes the notification back unless it pushed a newer one about the
//! pane since. The host's list and a pane's output arrive apart, so an entry
//! is tied only once the pane's output is parsed up to where the push was
//! made: until then it may tell of an older turn, and what it says does not
//! show that. A push the inbox has no entry for stays on the phone.

use stencil_term::{OutputPoint, status::State};

use super::{
	Session,
	hosts::{HostId, HostState, host_of, native},
};
use crate::{daemon::wire::StandingPush, inbox::Kind};

/// The pushes a host said stand on this phone.
#[derive(Debug, Default)]
pub(super) struct Standing {
	/// The grant they were pushed with, which numbers them.
	grant:  String,
	/// The last one about each pane.
	pushes: Vec<StandingPush>,
}

impl Session {
	/// Host `host`'s daemon said the pushes of grant `grant` that stand:
	/// [`Self::tie_pushes`] finds their entries.
	pub(super) fn hear_pushes(&mut self, host: HostId, grant: String, pushes: Vec<StandingPush>) {
		// What was dealt with goes by the numbers it had.
		self.tell_dealt();
		let Some(h) = self.host_mut(host) else {
			return;
		};
		let earlier = std::mem::replace(&mut h.pushes, Standing { grant, pushes });
		if h.pushes.grant != earlier.grant {
			self.inbox.untie(|pane| host_of(pane) == host);
		}
	}

	/// Ties the entries to the pushes that tell of them, now that the panes'
	/// output is parsed and what it raised is recorded; true when an entry
	/// reads otherwise since.
	///
	/// An entry from no later than its push takes the push's text, in place:
	/// the turn or wait pushed may have come with a fresh screen, which
	/// raises nothing. A later one keeps its own: the push is older, and the
	/// host takes it back only while it pushed nothing since. One from an
	/// unknown point or another run is tied only when it says the same, and so
	/// is a notice, though never while the program reports a wait: the push is
	/// about that then, which has an entry of its own. A notice too long for
	/// the host to keep whole is never tied: another may begin the same.
	pub(super) fn tie_pushes(&mut self) -> bool {
		self.tell_dealt();
		let entries = self.inbox.entries();
		let mut ties = Vec::new();
		for (i, entry) in entries.iter().enumerate() {
			let Some(host) = self.host(host_of(entry.pane)) else {
				continue;
			};
			let Some(push) = host
				.pushes
				.pushes
				.iter()
				.find(|p| p.pane == native(entry.pane) && p.state.alert() == Some(entry.alert))
			else {
				continue;
			};
			let newer = |e: &crate::inbox::Entry| e.pane == entry.pane && e.alert == entry.alert;
			if entry.push == Some(push.seq) || entries[..i].iter().any(newer) {
				continue;
			}
			let Some(pane) = self.pane(entry.pane) else {
				continue;
			};
			let notice = entry.kind() == Kind::Waiting;
			if notice && pane.state() == Some(State::Blocked) {
				continue;
			}
			let covers = |at: Option<OutputPoint>| at.is_some_and(|at| at.covers(push.at));
			let asleep = || host.link.client().and_then(|c| c.asleep_at(push.pane));
			let parsed = covers(pane.reached) || (pane.hibernated && covers(asleep()));
			if !parsed {
				continue;
			}
			// An entry of a state reported without a message says the pane's
			// label, or nothing once it was refreshed.
			let silent = !notice && push.message.is_empty();
			let same = entry.detail == push.message || (silent && entry.detail == pane.label());
			if same || (!notice && entry.past(push.at)) {
				ties.push((entry.seq, push.seq, None));
			} else if !notice && entry.by(push.at) {
				let says = if silent {
					pane.label()
				} else {
					push.message.clone()
				};
				ties.push((entry.seq, push.seq, Some(says)));
			}
		}
		let mut changed = false;
		for (seq, push, says) in ties {
			changed |= says.is_some();
			self.inbox.tie(seq, push, says);
		}
		if changed {
			self.version += 1;
		}
		changed
	}

	/// Tells the attached hosts which of their pushes the user dealt with
	/// here. One that is away does not hear: its notification stays. No other
	/// entry is tied to them any more.
	pub(crate) fn tell_dealt(&mut self) {
		for (pane, seq) in self.inbox.take_dealt() {
			let Some(h) = self.host_mut(host_of(pane)) else {
				continue;
			};
			h.pushes.pushes.retain(|push| push.seq != seq);
			if matches!(h.link.state, HostState::Connected | HostState::Stalled)
				&& let Some(client) = h.link.client()
			{
				client.push_seen(&h.pushes.grant, native(pane), seq);
			}
		}
	}
}

#[cfg(all(test, desktop))]
mod tests {
	use std::sync::Arc;

	use bytes::Bytes;
	use parking_lot::Mutex;
	use stencil_encoding::base64::{Engine as _, STANDARD};

	use super::*;
	use crate::{
		attention::AttentionState::{self, Finished, Waiting},
		daemon::{
			client::{self, Client, Welcome},
			identity::Identity,
			wire::{Reply, Request, VERSION},
		},
		session::Alert,
		settings::Settings,
	};

	/// The host daemon's run.
	const RUN: u64 = 7;

	/// No push.
	const NONE: [u64; 0] = [];

	/// What a program prints to report `state` saying `message`.
	fn reports(state: &str, message: &str) -> String {
		format!("\x1b]7501;state={state}:msg={}\x07", STANDARD.encode(message))
	}

	/// A phone attached to a host, with a pane there out of sight. What it
	/// sends the host is recorded.
	struct Phone {
		session: Session,
		pane:    u64,
		client:  Client,
		sent:    Arc<Mutex<Vec<Request>>>,
	}

	impl Phone {
		fn new() -> Self {
			let mut session = Session::new(Settings::default(), std::env::temp_dir(), true);
			session.set_wake(stencil_thread::Wake::Noop);
			let home = session.space;
			let (client, sent) = client::recording_every(VERSION);
			let welcome = Welcome {
				ids:      1 << 20,
				layout:   None,
				identity: Identity::local(),
				conn:     1,
				build:    None,
				version:  VERSION,
				plugins:  None,
				window:   Some(String::new()),
			};
			let host = session
				.attach_client("me@devbox", client.clone(), welcome)
				.expect("the host attaches");
			session.new_space_on(host, None);
			let pane = session.focus_id().expect("a pane on the host");
			assert_eq!(host_of(pane), host);
			session.switch_space(home);
			session.window_focused = true;
			let mut phone = Self { session, pane, client, sent };
			phone.lists(RUN);
			phone
		}

		/// The daemon, in its run `run`, lists the pane.
		fn lists(&mut self, run: u64) {
			let panes = vec![native(self.pane)];
			self.client.hear(Reply::Panes { epoch: run, panes });
			self.session.poll();
		}

		/// The pane's output number `count` arrives: its program reports
		/// `state` saying `message`.
		fn prints(&mut self, count: u64, state: &str, message: &str) {
			self.outputs(count, reports(state, message));
		}

		/// The pane's program sends a notice saying `text`, as output number
		/// `count`.
		fn notices(&mut self, count: u64, text: &str) {
			self.outputs(count, format!("\x1b]9;{text}\x07"));
		}

		/// `bytes` arrive as the pane's output number `count`.
		fn outputs(&mut self, count: u64, bytes: String) {
			let (pane, bytes) = (native(self.pane), Bytes::from(bytes));
			self
				.client
				.hear(Reply::Output { pane, bytes, seq: count, credit: 0 });
			self.session.poll();
		}

		/// A turn ends saying `message`, with output number `count`.
		fn finishes(&mut self, count: u64, message: &str) {
			self.prints(count - 1, "working", "");
			self.prints(count, "done", message);
		}

		/// The host pushed `seq` last about the pane, after output number
		/// `count`.
		fn stands(&mut self, seq: u64, count: u64, state: AttentionState, message: &str) {
			self.stands_in("g2", OutputPoint { run: RUN, count }, seq, state, message);
		}

		fn stands_in(
			&mut self,
			grant: &str,
			at: OutputPoint,
			seq: u64,
			state: AttentionState,
			message: &str,
		) {
			let (pane, message) = (native(self.pane), message.to_owned());
			let pushes = vec![StandingPush { pane, state, seq, message, at }];
			self
				.client
				.hear(Reply::Pushes { grant: grant.to_owned(), pushes });
			self.session.poll();
		}

		/// The daemon sends the pane's screen afresh, as of output `count`.
		fn screen(&mut self, count: u64) {
			self.screen_of(count, "");
		}

		/// [`Self::screen`] of a program that printed `bytes`.
		fn screen_of(&mut self, count: u64, bytes: &str) {
			let mut screen = stencil_term::Screen::new(80, 24);
			screen.feed(bytes.as_bytes());
			let pane = native(self.pane);
			self.client.hear(Reply::Snapshot {
				pane,
				cols: 80,
				rows: 24,
				exited: None,
				keep_open: false,
				screen: Bytes::from(screen.save()),
				instance: 1,
				restart_id: 0,
			});
			self.client.hear(Reply::Synced {
				pane,
				seq: count,
				lines: 0,
				replayed: false,
				gone: false,
				generation: 0,
				child_pid: None,
			});
			self.session.poll();
		}

		/// What the inbox lists.
		fn listed(&self) -> Vec<(Alert, &str)> {
			let entries = self.session.inbox.entries().iter();
			entries.map(|e| (e.alert, e.detail.as_str())).collect()
		}

		/// Dismisses the newest entry: the numbers of the pushes the host is
		/// told of.
		fn dismiss(&mut self) -> Vec<u64> {
			let seq = self.session.inbox.entries()[0].seq;
			self.session.dismiss_entry(seq);
			self.dealt()
		}

		/// The numbers of the pushes the host is told are dealt with since the
		/// last call.
		fn dealt(&mut self) -> Vec<u64> {
			self.session.tell_dealt();
			let sent = std::mem::take(&mut *self.sent.lock());
			sent
				.into_iter()
				.filter_map(|request| match request {
					Request::PushSeen { pane, seq, .. } => {
						assert_eq!(pane, native(self.pane));
						Some(seq)
					},
					_ => None,
				})
				.collect()
		}
	}

	#[test]
	fn an_older_turn_parsed_after_the_list_names_no_newer_push() {
		// What the older turn and the pushed one say: a turn without a message
		// reads as the pane's label, as any other such turn does.
		for (older, pushed) in [("A", "B"), ("", "")] {
			let mut phone = Phone::new();
			phone.finishes(2, "Z");
			phone.stands(9, 6, Finished, pushed);
			assert_eq!(phone.listed(), [(Alert::Finished, "Z")], "the list came first");
			phone.finishes(4, older);
			assert_eq!(phone.dismiss(), NONE, "{older:?}: the newer one is yet to come");
			phone.finishes(6, pushed);
			assert_eq!(phone.dismiss(), [9], "{pushed:?}");
			assert_eq!(phone.dealt(), NONE, "once");
		}
	}

	#[test]
	fn an_entry_that_went_on_past_its_push_keeps_its_text_and_names_it() {
		let mut phone = Phone::new();
		phone.finishes(4, "C");
		phone.stands(9, 2, Finished, "B");
		assert_eq!(phone.listed(), [(Alert::Finished, "C")], "the first list is of an older turn");
		assert_eq!(phone.dismiss(), [9]);

		// The next turn takes the entry's place.
		let mut phone = Phone::new();
		phone.finishes(2, "B");
		phone.stands(9, 2, Finished, "B");
		phone.finishes(4, "C");
		assert_eq!(phone.listed(), [(Alert::Finished, "C")]);
		assert_eq!(phone.dismiss(), [9]);

		// The wait asks something else since.
		let mut phone = Phone::new();
		phone.prints(1, "blocked", "Allow edit?");
		phone.stands(9, 1, Waiting, "Allow edit?");
		phone.prints(2, "blocked", "Run tests?");
		assert_eq!(phone.listed(), [(Alert::Waiting, "Run tests?")]);
		assert_eq!(phone.dismiss(), [9]);
	}

	#[test]
	fn an_entry_not_known_to_be_past_a_push_that_says_otherwise_names_none() {
		// A notice may be another one than the host pushed.
		let mut phone = Phone::new();
		phone.notices(2, "Look at that");
		phone.stands(9, 1, Waiting, "Look at this");
		assert_eq!(phone.dismiss(), NONE, "a notice");

		let mut phone = Phone::new();
		phone
			.session
			.record_status_wait(phone.pane, Some("Run tests?".to_owned()));
		phone.outputs(2, "text".to_owned());
		phone.stands(9, 1, Waiting, "Allow edit?");
		assert_eq!(phone.dismiss(), NONE, "from an unknown point");

		let mut phone = Phone::new();
		phone.finishes(40, "C");
		phone.lists(RUN + 1);
		let at = OutputPoint { run: RUN + 1, count: 1 };
		phone.stands_in("g2", at, 9, Finished, "B");
		phone.screen(3);
		assert_eq!(phone.listed(), [(Alert::Finished, "C")]);
		assert_eq!(phone.dismiss(), NONE, "from the run before");
	}

	#[test]
	fn an_entry_whose_output_went_on_past_the_push_is_tied_by_its_text() {
		let mut phone = Phone::new();
		phone.finishes(2, "B");
		phone.stands(9, 1, Finished, "B");
		assert_eq!(phone.dismiss(), [9]);
	}

	#[test]
	fn an_entry_without_a_message_keeps_its_push_as_its_metadata_changes() {
		let states = [("blocked", Waiting, "progress=50"), ("done", Finished, "tokens=5")];
		for (state, pushed, more) in states {
			let mut phone = Phone::new();
			phone.outputs(1, format!("\x1b]7501;state={state}\x07"));
			phone.stands(9, 1, pushed, "");
			phone.outputs(2, format!("\x1b]7501;state={state}:{more}\x07"));
			assert_eq!(phone.dismiss(), [9], "{state}");
		}
	}

	#[test]
	fn a_push_refreshes_its_entry_without_another_alert() {
		let mut phone = Phone::new();
		phone.prints(1, "blocked", "Allow edit?");
		let pane = phone.pane;
		let seen = phone.session.pane_mut(pane).expect("the pane");
		seen.signals.alert = None;
		let before = phone.session.inbox.entries()[0].clone();
		// The next wait was missed: the pane's screen comes whole.
		phone.stands(9, 5, Waiting, "Run tests?");
		phone.screen(5);
		assert_eq!(phone.listed(), [(Alert::Waiting, "Run tests?")]);
		let after = phone.session.inbox.entries()[0].clone();
		assert_eq!((after.seq, after.count, after.at), (before.seq, 1, before.at));
		let mark = phone.session.pane(pane).expect("the pane").signals.alert;
		assert_eq!(mark, None, "not unread again");
		assert_eq!(phone.dismiss(), [9]);
	}

	#[test]
	fn a_host_that_started_again_counts_anew() {
		let mut phone = Phone::new();
		phone.finishes(40, "B");
		phone.lists(RUN + 1);
		let at = OutputPoint { run: RUN + 1, count: 0 };
		phone.stands_in("g2", at, 9, Finished, "B");
		assert_eq!(phone.session.inbox.entries()[0].push, None, "its screen is yet to come");
		phone.screen(3);
		assert_eq!(phone.dismiss(), [9]);
	}

	#[test]
	fn a_push_of_another_kind_or_without_an_entry_is_left_alone() {
		let mut phone = Phone::new();
		phone.stands(9, 0, Finished, "All green");
		assert_eq!(phone.listed(), []);
		phone.prints(1, "blocked", "Allow edit?");
		assert_eq!(phone.dismiss(), NONE);
	}

	#[test]
	fn a_push_about_a_reported_wait_leaves_an_older_notice_alone() {
		let notice = [(Alert::Waiting, "Look at this")];
		let waits = || {
			let mut phone = Phone::new();
			phone.notices(1, "Look at this");
			phone.prints(2, "blocked", "Allow edit?");
			phone.stands(9, 2, Waiting, "Allow edit?");
			phone
		};
		// The wait ends before the host's next list arrives.
		let mut phone = waits();
		phone.prints(3, "working", "");
		assert_eq!(phone.listed(), notice);
		assert_eq!(phone.dismiss(), NONE);
		// A list that still holds the push crosses what the user dealt with.
		let mut phone = waits();
		assert_eq!(phone.dismiss(), [9]);
		phone.stands(9, 2, Waiting, "Allow edit?");
		assert_eq!(phone.listed(), notice);
		assert_eq!(phone.dismiss(), NONE);
		// Nor does the same text make it the wait, which came with a screen.
		let mut phone = Phone::new();
		phone.notices(1, "Allow edit?");
		phone.stands(9, 5, Waiting, "Allow edit?");
		phone.screen_of(5, &reports("blocked", "Allow edit?"));
		assert_eq!(phone.dismiss(), NONE);
	}

	#[test]
	fn a_long_notice_that_begins_as_the_pushed_one_names_no_push() {
		let text = |end: &str| format!("{}{end}", "é".repeat(2000));
		let mut phone = Phone::new();
		phone.notices(1, &text("first"));
		// The second one came with a screen, so nothing lists it.
		phone.stands(9, 5, Waiting, &format!("{}…", "é".repeat(1022)));
		phone.screen(5);
		assert_eq!(phone.listed(), [(Alert::Waiting, &*text("first"))]);
		assert_eq!(phone.dismiss(), NONE);
	}

	#[test]
	fn a_new_grant_forgets_the_numbers_of_the_one_before() {
		let mut phone = Phone::new();
		phone.finishes(2, "B");
		phone.stands(9, 2, Finished, "B");
		let later = OutputPoint { run: RUN, count: 8 };
		phone.stands_in("g3", later, 1, Finished, "D");
		assert_eq!(phone.dismiss(), NONE);
	}

	#[test]
	fn an_entry_dismissed_while_its_host_is_away_is_never_told() {
		let mut phone = Phone::new();
		phone.finishes(2, "B");
		phone.stands(9, 2, Finished, "B");
		let host = host_of(phone.pane);
		let away = HostState::Failed(String::new());
		phone.session.set_host_state(host, away);
		assert_eq!(phone.dismiss(), NONE);
		phone.session.set_host_state(host, HostState::Connected);
		assert_eq!(phone.dealt(), NONE);
	}

	#[test]
	fn only_what_the_user_dealt_with_is_told() {
		let waiting = || {
			let mut phone = Phone::new();
			phone.prints(1, "blocked", "Allow edit?");
			phone.stands(9, 1, Waiting, "Allow edit?");
			phone
		};
		let mut phone = waiting();
		phone.session.close_pane(phone.pane);
		assert_eq!(phone.dealt(), [9], "closed here");
		let mut phone = waiting();
		phone.session.clear_alert(phone.pane);
		assert_eq!(phone.dealt(), [9], "read here");

		let mut phone = waiting();
		phone.prints(2, "working", "");
		assert_eq!(phone.listed(), []);
		assert_eq!(phone.dealt(), NONE, "the wait ended");
		let mut phone = waiting();
		phone.session.mark_answered(phone.pane);
		assert_eq!(phone.listed(), []);
		assert_eq!(phone.dealt(), NONE, "answered elsewhere, perhaps");
	}

	#[test]
	fn a_session_its_program_ends_leaves_the_pushes_of_its_other_panes() {
		let mut phone = Phone::new();
		phone.finishes(2, "All green");
		phone.stands(9, 2, Finished, "All green");
		let home = phone.session.space;
		phone.session.focus(phone.pane);
		phone.session.split(crate::layout::Axis::Row);
		let run = phone.session.focus_id().expect("the split");
		phone
			.session
			.pane_mut(run)
			.expect("the pane")
			.end_on_success = true;
		phone.session.switch_space(home);
		assert_eq!(phone.session.inbox.entries()[0].push, Some(9));
		phone
			.client
			.hear(Reply::Exited { pane: native(run), status: 0 });
		phone.session.poll();
		assert!(phone.session.pane(phone.pane).is_none(), "the session ended");
		assert_eq!(phone.dealt(), NONE);
	}
}
