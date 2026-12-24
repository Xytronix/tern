//! Idle panes give up their oldest scrollback to save memory (Settings ›
//! Terminal › Scrolling › Idle scrollback limit; off by default).
//!
//! The daemon alone decides, at its idle scan ([`super::SCAN_EVERY`]), and
//! syncs the pane's mirrors afresh, as after a renumbering: each takes the
//! screen and pages in what scrollback is left. A pane is idle once all of
//! these are as long ago as the setting says:
//!
//! - its program last wrote,
//! - it last took input, typed, pasted, or sent by a script or plugin,
//! - a window last showed it, or held it: out of sight but scrolled back, with
//!   text selected or searched ([`super::Request::Held`]).
//!
//! A program that runs without a word does not keep its pane busy, unless it
//! says that it works or waits on its user. The usual limit
//! (`scrollback_lines`) stays in force throughout, so a trimmed pane grows
//! again with new output; what was dropped does not come back.

use std::time::{Duration, Instant};

use super::{Daemon, wire};
use crate::{attention::AttentionState, settings::Settings};

/// The user's limit on idle panes, read again at each idle scan.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct IdleScrollback {
	/// The newest lines an idle pane keeps (0: all).
	pub(super) lines: usize,
	/// How long a pane idles first.
	pub(super) after: Duration,
}

impl From<&Settings> for IdleScrollback {
	fn from(settings: &Settings) -> Self {
		Self {
			lines: settings.idle_scrollback_lines,
			after: Duration::from_secs(u64::from(settings.idle_scrollback_minutes) * 60),
		}
	}
}

impl Daemon {
	/// Notes which panes are being viewed, and trims those idle past the
	/// user's limit. Panes that sleep, mirror tmux or belong to a plugin,
	/// those on the alternate screen or with a live surface (a chat's window
	/// keeps state a fresh screen lacks) and those an older window sees, which
	/// cannot say it holds them, stay whole.
	pub(super) fn trim_idle(&mut self) {
		let now = Instant::now();
		let IdleScrollback { lines, after } = self.defaults.idle_scrollback;
		let on = lines != 0 && lines < self.defaults.looks.scrollback && self.life.upgrade.is_none();
		let mut trimmed = Vec::new();
		for (&id, p) in &mut self.panes {
			let (mut viewed, mut behind) = (false, false);
			for c in self
				.clients
				.values()
				.filter(|c| c.conn.ready && c.conn.kind.is_window() && c.key.sees(&p.window))
			{
				viewed |= !c.view.said || c.view.shown.contains(&id) || c.view.held.contains(&id);
				behind |= c.conn.version < wire::IDLE_SCROLLBACK_LEVEL;
			}
			// Noted with the limit off too: turned on, it must not find a pane
			// just left idle since long ago.
			if viewed {
				p.viewed_at = now;
			}
			let active = p.wrote_at.max(p.last_input_at).max(p.viewed_at);
			if !on
				|| behind
				|| now.duration_since(active) < after
				|| !p.sleep.is_awake()
				|| p.shadow.is_some()
				|| p.cc.is_some()
				|| p.plugin.is_some()
				|| matches!(p.attention.state(), AttentionState::Working | AttentionState::Waiting)
			{
				continue;
			}
			let screen = p.term.screen();
			if screen.alt_screen()
				|| screen.surfaces().live().is_some()
				|| screen
					.status()
					.current()
					.is_some_and(|record| record.state.under_way())
			{
				continue;
			}
			let dropped = p.term.screen_mut().trim_scrollback(lines);
			if dropped > 0 {
				tracing::debug!(pane = id, dropped, "idle pane's scrollback trimmed");
				p.state_dirty = true;
				// A mirror away now takes the screen when it is back.
				p.sent.trimmed(p.seq);
				trimmed.push(id);
			}
		}
		self.saves.dirty |= !trimmed.is_empty();
		for pane in trimmed {
			let mirrors: Vec<u64> = self
				.clients
				.iter()
				.filter(|(_, c)| c.view.synced(pane))
				.map(|(&id, _)| id)
				.collect();
			for client in mirrors {
				self.sync(client, pane, self.epoch, None);
			}
		}
	}
}

#[cfg(all(test, desktop))]
mod tests {
	use std::path::Path;

	use super::{
		super::{
			Note, Reply, Request,
			state::Store,
			tests::{applied, fed_pane, heard, synced, welcomed, written},
		},
		*,
	};

	const AFTER: Duration = Duration::from_secs(60);

	/// A daemon trimming panes idle for [`AFTER`] to `lines`, with pane 7, 1000
	/// lines long and idle for twice that, and window 1, which shows pane 8.
	fn idle(lines: usize) -> (Daemon, super::super::tests::Frames) {
		let (_, notes) = super::super::channel().expect("channel");
		let mut daemon = Daemon::new(Path::new("daemon.sock"), Store::new(None), notes);
		daemon.defaults.idle_scrollback = IdleScrollback { lines, after: AFTER };
		fed_pane(&mut daemon, 7, "");
		output(&mut daemon, 0..1000);
		let window = welcomed(&mut daemon, 1);
		daemon.note(Note::Request(1, Request::Shown { panes: vec![8] }));
		rest(&mut daemon);
		heard(&window);
		(daemon, window)
	}

	fn output(daemon: &mut Daemon, lines: std::ops::Range<usize>) {
		for n in lines {
			written(daemon, 7, format!("line {n}\r\n").as_bytes());
		}
	}

	/// Pane 7 last did anything twice [`AFTER`] ago.
	fn rest(daemon: &mut Daemon) {
		let then = Instant::now()
			.checked_sub(AFTER * 2)
			.expect("the machine is up that long");
		let p = daemon.panes.get_mut(&7).expect("the pane");
		(p.wrote_at, p.last_input_at, p.viewed_at) = (then, then, then);
	}

	fn kept(daemon: &Daemon) -> usize {
		daemon.panes[&7].term.screen().history_len()
	}

	#[test]
	fn an_idle_pane_keeps_its_newest_lines_and_grows_again() {
		let (mut daemon, _window) = idle(100);
		let whole = daemon.panes[&7].term.screen().scrollback_text();
		daemon.trim_idle();
		assert_eq!(kept(&daemon), 100);
		assert!(whole.ends_with(&daemon.panes[&7].term.screen().scrollback_text()));
		output(&mut daemon, 1000..1500);
		assert_eq!(kept(&daemon), 600, "the usual limit is back");
		daemon.trim_idle();
		assert_eq!(kept(&daemon), 600, "it just wrote");
	}

	#[test]
	fn off_or_at_the_usual_limit_nothing_goes() {
		let (mut daemon, _window) = idle(0);
		daemon.trim_idle();
		assert_eq!(kept(&daemon), 997);
		daemon.defaults.idle_scrollback.lines = 500;
		daemon.defaults.looks.scrollback = 500;
		daemon.trim_idle();
		assert_eq!(kept(&daemon), 997);
	}

	#[test]
	fn a_pane_in_use_is_left_alone() {
		type Use = fn(&mut Daemon);
		let uses: [(&str, Use); 8] = [
			("shown", |d| d.note(Note::Request(1, Request::Shown { panes: vec![7] }))),
			("held", |d| d.note(Note::Request(1, Request::Held { panes: vec![7] }))),
			("looked at between two scans", |d| {
				d.note(Note::Request(1, Request::Shown { panes: vec![7] }));
				d.note(Note::Request(1, Request::Shown { panes: vec![8] }));
			}),
			("typed in", |d| {
				d.panes.get_mut(&7).unwrap().last_input_at = Instant::now();
			}),
			("just hidden", |d| {
				d.panes.get_mut(&7).unwrap().viewed_at = Instant::now();
			}),
			("on the alternate screen", |d| {
				written(d, 7, b"\x1b[?1049h");
				rest(d);
			}),
			("showing a live surface", |d| {
				let open = b"\x1b_tsp;o;{\"id\":\"s:1\",\"mode\":\"inline\"}\x1b\\";
				written(d, 7, open);
				rest(d);
				assert!(d.panes[&7].term.screen().surfaces().live().is_some());
			}),
			("seen by an older window", |d| {
				d.clients.get_mut(&1).unwrap().conn.version = wire::IDLE_SCROLLBACK_LEVEL - 1;
			}),
		];
		for (name, act) in uses {
			let (mut daemon, _window) = idle(100);
			act(&mut daemon);
			let before = kept(&daemon);
			daemon.trim_idle();
			assert_eq!(kept(&daemon), before, "{name}");
		}
	}

	/// A mirror in sync gets the screen again, and one that was away does not
	/// resume over the trim: both page in only what the daemon kept.
	#[test]
	fn mirrors_follow_a_trim() {
		let (mut daemon, window) = idle(100);
		let epoch = daemon.epoch;
		synced(&mut daemon, &window, 1, 7, epoch, None);
		let seq = daemon.panes[&7].seq;
		daemon.trim_idle();
		let replies = applied(&mut daemon, &window, 1);
		let [Reply::Snapshot { screen, .. }, .., Reply::Synced { lines, generation, .. }] =
			&replies[..]
		else {
			panic!("a fresh screen: {replies:?}");
		};
		daemon.note(Note::Request(1, Request::HistoryPage {
			pane:       7,
			before:     *lines,
			max:        1 << 20,
			generation: *generation,
			request:    1,
		}));
		let pages = applied(&mut daemon, &window, 1);
		let [Reply::History { bytes, more: false, .. }] = &pages[..] else {
			panic!("one last page: {pages:?}");
		};
		let mut mirror =
			stencil_term::Screen::restore(screen, stencil_term::Config::default()).expect("restores");
		mirror.restore_history(bytes).expect("restores");
		assert_eq!(mirror.scrollback_text(), daemon.panes[&7].term.screen().scrollback_text());

		let back = synced(&mut daemon, &window, 1, 7, epoch, Some(seq));
		assert!(matches!(&back[..], [Reply::Snapshot { .. }, ..]), "{back:?}");
		daemon.trim_idle();
		assert_eq!(heard(&window), [], "nothing more to trim");
	}
}
