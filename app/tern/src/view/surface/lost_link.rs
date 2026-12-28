//! Gestures on a chat whose link is lost under them, or was as they began:
//! nothing they ask for reaches the program, which may show something else by
//! the time the link is back.

use std::sync::{
	Arc,
	atomic::{AtomicU64, Ordering},
};

use serde_json::{Value, json};
use stencil_math::Vec2;
use stencil_term::{Inbox, Link, Terminal};
use stencil_ui::{InputEvent, Modifiers, Pointer, PointerButton, PointerType, ScrollPhase};

use crate::{
	daemon::{
		client::{self, Welcome},
		identity::Identity,
		wire::{self, Request},
	},
	session::{
		Session,
		hosts::{HostId, HostState},
	},
	settings::Settings,
	view::{
		Tern,
		commands::Command,
		phone,
		stage::tests::{captured_events, chat_screen, deliver, frame_at, surface_screen},
	},
};

/// A link that is lost while the count of its losses and returns is odd.
struct Flaky(flume::Sender<Vec<u8>>, Arc<AtomicU64>);

impl Link for Flaky {
	fn write(&mut self, bytes: &[u8]) {
		self.0.send(bytes.to_vec()).expect("the test reads it");
	}

	fn holds_input(&self) -> bool {
		self.1.load(Ordering::Relaxed) % 2 == 1
	}

	fn epoch(&self) -> u64 {
		self.1.load(Ordering::Relaxed).div_ceil(2)
	}

	fn resize(&mut self, _: u16, _: u16, _: u16, _: u16) {}

	fn paste(&mut self, text: &str, _: Vec<(String, Vec<u8>)>) {
		self.write(text.as_bytes());
	}

	fn exit_status(&mut self) -> Option<i32> {
		None
	}

	fn clear(&mut self) {
		self.write(b"\x0c");
	}
}

/// A window showing a chat, or a plain shell, on a [`Flaky`] link, or a shell
/// of a host whose link is the client's own ([`Chat::on_host`]).
pub(in crate::view) struct Chat {
	pub app: Tern,
	turns:   Arc<AtomicU64>,
	link:    flume::Sender<Vec<u8>>,
	sent:    flume::Receiver<Vec<u8>>,
	now:     f64,
	host:    Option<HostId>,
}

/// What a host's daemon was sent.
pub(in crate::view) type Sent = Arc<parking_lot::Mutex<Vec<Request>>>;

impl Chat {
	/// `ops` drawn over a short chat, on a phone or a desktop window.
	pub fn new(on_phone: bool, ops: &Value) -> Self {
		let mut screen = chat_screen(1);
		let frame = json!({"sf": "s1", "s": 2, "ops": ops});
		screen.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
		Self::showing(on_phone, screen)
	}

	fn showing(on_phone: bool, screen: stencil_term::Screen) -> Self {
		Self::set_up(Settings::default(), on_phone, screen)
	}

	/// A shell pane, plain.
	pub fn shell(settings: Settings, on_phone: bool) -> Self {
		Self::set_up(settings, on_phone, stencil_term::Screen::new(80, 24))
	}

	/// A window on host `box`'s shell, with what its daemon is sent.
	pub fn on_host() -> (Self, HostId, Sent) {
		Self::with_daemon(false)
	}

	pub fn with_daemon(local: bool) -> (Self, HostId, Sent) {
		let mut app = Tern::new(Session::new(Settings::default(), std::env::temp_dir(), true));
		app.session.set_wake(stencil_thread::Wake::Noop);
		app.ui.set_viewport(1280.0, 800.0, 1.0);
		let (client, asked) = client::recording(wire::VERSION, None);
		let welcome = Welcome {
			ids:      1 << 20,
			layout:   None,
			identity: Identity::local(),
			conn:     1,
			build:    None,
			version:  wire::VERSION,
			plugins:  None,
			window:   Some(String::new()),
		};
		let host = if local {
			app.session.attach(client, welcome);
			crate::session::hosts::LOCAL
		} else {
			let host = app
				.session
				.attach_client("can@box", client, welcome)
				.expect("the host attaches");
			app.session.set_host_state(host, HostState::Connected);
			app.session.switch_host(host);
			host
		};
		let (link, sent) = flume::unbounded();
		let mut chat = Self { app, turns: Arc::default(), link, sent, now: 0.0, host: Some(host) };
		(0..5).for_each(|_| chat.frame());
		(chat, host, asked)
	}

	fn set_up(settings: Settings, on_phone: bool, screen: stencil_term::Screen) -> Self {
		let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
		app.session.set_wake(stencil_thread::Wake::Noop);
		if on_phone {
			app.ui.set_viewport(390.0, 844.0, 1.0);
			phone::Script::Phone(None)
				.run(&mut app)
				.expect("the phone client");
		} else {
			app.ui.set_viewport(1280.0, 800.0, 1.0);
		}
		let pane = app.session.focus_id().expect("a pane");
		let (tx, sent) = flume::unbounded();
		let turns = Arc::new(AtomicU64::new(0));
		app.session.pane_mut(pane).expect("the pane").term =
			Some(Terminal::remote(screen, Flaky(tx.clone(), Arc::clone(&turns)), &Inbox::new()));
		let mut chat = Self { app, turns, link: tx, sent, now: 0.0, host: None };
		// Its arrival, and what it says of itself as it does.
		for _ in 0..10 {
			chat.frame();
		}
		chat.said();
		chat
	}

	pub fn frame(&mut self) {
		self.app.render();
		self.now += 100.0;
		frame_at(&mut self.app, self.now);
		deliver(&mut self.app);
	}

	/// The shell of `pane` came up at its prompt; [`Self::said`] tells what is
	/// typed there.
	pub fn prompt(&mut self, pane: u64) {
		let mut screen = stencil_term::Screen::new(80, 24);
		screen.feed(b"$ ");
		let link = Flaky(self.link.clone(), Arc::default());
		self.app.session.pane_mut(pane).expect("the pane").term =
			Some(Terminal::remote(screen, link, &Inbox::new()));
	}

	/// The link is lost, or back.
	pub fn turn(&mut self) {
		let back = self.turns.fetch_add(1, Ordering::Relaxed) % 2 == 1;
		if let Some(host) = self.host {
			let lost = HostState::Reconnecting { attempt: 1, error: String::from("gone") };
			let state = if back { HostState::Connected } else { lost };
			self.app.session.set_host_state(host, state);
		}
		self.frame();
	}

	/// The middle of the first element `selector` matches.
	pub fn at(&self, selector: &str) -> Vec2 {
		let nodes = self.app.ui.query_all(selector).expect("a selector");
		let &node = nodes
			.first()
			.unwrap_or_else(|| panic!("nothing matches {selector}"));
		self.app.ui.rect_now(node).raw().center()
	}

	fn input(&mut self, event: InputEvent) {
		self.app.stage.lend_terms(&mut self.app.session);
		self.app.ui.handle_input(event);
		self.app.stage.reclaim_terms(&mut self.app.session);
		deliver(&mut self.app);
	}

	fn down(&mut self, at: Vec2) {
		self.press(at, Pointer::MOUSE, PointerButton::Primary);
	}

	fn press(&mut self, at: Vec2, pointer: Pointer, button: PointerButton) {
		self.input(InputEvent::PointerDown {
			x: at.x,
			y: at.y,
			button,
			clicks: 1,
			pointer,
			mods: Modifiers::default(),
		});
	}

	pub fn drag(&mut self, to: Vec2) {
		self.input(InputEvent::PointerMove {
			x:       to.x,
			y:       to.y,
			pointer: Pointer::MOUSE,
			mods:    Modifiers::default(),
		});
	}

	fn up(&mut self, at: Vec2) {
		self.release(at, Pointer::MOUSE, PointerButton::Primary);
	}

	fn release(&mut self, at: Vec2, pointer: Pointer, button: PointerButton) {
		self.lift(at, pointer, button);
		// A frame of the document alone may come before the window's.
		self.now += 1.0;
		frame_at(&mut self.app, self.now);
		self.frame();
	}

	/// [`Self::release`] before any frame.
	fn lift(&mut self, at: Vec2, pointer: Pointer, button: PointerButton) {
		self.input(InputEvent::PointerUp {
			x: at.x,
			y: at.y,
			button,
			pointer,
			mods: Modifiers::default(),
		});
	}

	/// Clicks at each of `spots` before the next frame, so that the program is
	/// told of all of it at once or, the link turning `before` the first press
	/// and `during` it, of nothing: what reached it.
	fn click_at_once(
		&mut self,
		spots: &[Vec2],
		before: usize,
		during: usize,
	) -> (Vec<u8>, Vec<String>) {
		(0..before).for_each(|_| self.turn());
		for (i, &at) in spots.iter().enumerate() {
			self.down(at);
			if i == 0 {
				(0..during).for_each(|_| self.turn());
			}
			self.lift(at, Pointer::MOUSE, PointerButton::Primary);
		}
		self.frame();
		if (before + during) % 2 == 1 {
			self.turn();
		}
		self.frame();
		self.said()
	}

	/// What reached the program since the last call: the keys pressed for it,
	/// and its events but those the view sends on its own.
	pub fn said(&self) -> (Vec<u8>, Vec<String>) {
		let (mut keys, mut events) = (Vec::new(), Vec::new());
		for bytes in self.sent.drain() {
			if !bytes.starts_with(b"\x1b_tsp;") {
				keys.extend(bytes);
				continue;
			}
			events.extend(
				captured_events(&bytes)
					.iter()
					.filter_map(|event| event["ev"].as_str())
					.filter(|ev| !matches!(*ev, "ack" | "resize" | "visible" | "checkout" | "focus"))
					.map(str::to_owned),
			);
		}
		(keys, events)
	}

	/// Clicks what `selector` matches, the link turning `before` the press and
	/// `during` it, then back up: what reached the program.
	pub fn click(&mut self, selector: &str, before: usize, during: usize) -> (Vec<u8>, Vec<String>) {
		(0..before).for_each(|_| self.turn());
		let at = self.at(selector);
		self.down(at);
		(0..during).for_each(|_| self.turn());
		self.up(at);
		if (before + during) % 2 == 1 {
			self.turn();
		}
		self.frame();
		self.said()
	}
}

/// The turns of the link that make a click stale: lost and back under it, lost
/// before it and back under it, lost before it and back after it.
pub(in crate::view) const STALE: [(usize, usize); 3] = [(0, 2), (1, 1), (1, 0)];

#[test]
fn no_event_of_a_click_that_spans_a_loss_reaches_the_program() {
	let picker = json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
	["add", "pk", "layer", null, {"id": "pk", "k": "picker", "p": {
		"title": "Models", "noun": "models", "size": "lg", "layout": "rows", "state": "ready",
		"items": [{"id": "a", "label": "Alpha"}, {"id": "b", "label": "Beta"}],
		"order": ["a", "b"], "selected": "a",
	}}]]);
	let kinds = json!([["add", "extra", "dock", null, {"id": "extra", "k": "col", "c": [
		{"id": "s", "k": "suggestions", "p": {"items": [{"id": "retry", "text": "Retry"}]}},
		{"id": "allow", "k": "button", "p": {
			"role": "test.allow", "text": "Allow", "actions": {"click": "allow"},
		}},
		{"id": "card", "k": "card", "p": {"head": "Tool", "collapsible": true, "collapsed": true},
			"c": [{"id": "t", "k": "text", "p": {"text": "inside"}}]},
	]}]]);
	for (on_phone, ops, selector, want) in [
		(true, &picker, "[data-id='pk'] [data-v='b']", &["select", "activate"][..]),
		(false, &kinds, "[data-id='s'] [data-item]", &["activate"][..]),
		(false, &kinds, "[data-id='allow']", &["action"][..]),
		(false, &kinds, "[data-id='card'] .sf-card-head", &["toggle"][..]),
	] {
		let mut chat = Chat::new(on_phone, ops);
		for (before, during) in STALE {
			let got = chat.click(selector, before, during);
			assert_eq!(got, (Vec::new(), Vec::new()), "{selector}: {before}, {during}");
		}
		assert_eq!(
			chat.click(selector, 0, 0),
			(Vec::new(), want.iter().map(|&ev| ev.into()).collect())
		);
	}
}

/// A tap on a control that stands for keys of the program is a tap, not typing
/// to keep: Done on a panel's sheet (Escape), and the rewind page's steppers
/// and branch pills (arrows).
#[test]
fn a_tap_that_presses_keys_is_dropped_with_the_link() {
	let panel = json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
		["add", "ov", "layer", null, {"id": "ov", "k": "overlay", "p": {
			"anchor": "center", "size": "lg", "modal": true,
			"role": "omp.overlay.jobs", "aria": "Background jobs",
		}, "c": [{"id": "empty", "k": "text", "p": {"text": "No background jobs"}}]}]]);
	let rewind = || {
		let recording = include_str!("../../../goldens/fixtures/omp-rewind.jsonl");
		let fork = super::messages(recording, None, Some(&"s:2#4".parse().expect("a frame")))
			.expect("a recording");
		let mut screen = crate::view::stage::tests::surface_screen();
		for (_, bytes) in fork {
			screen.feed(&bytes);
		}
		Chat::showing(true, screen)
	};
	for (selector, want) in [
		(".sf-ov-done", &b"\x1b"[..]),
		// In the top bar, outside the pane's grid.
		("#tn-ph-back", b"\x1b"),
		(".sf-rw-step", b"\x1b[A"),
		(".sf-rw-pill:not(.sf-on)", b"\x1b["),
	] {
		let mut chat = if selector == ".sf-ov-done" {
			Chat::new(true, &panel)
		} else {
			rewind()
		};
		for (before, during) in STALE {
			let (keys, _) = chat.click(selector, before, during);
			assert_eq!(keys, b"", "{selector}: {before}, {during}");
		}
		let (keys, _) = chat.click(selector, 0, 0);
		assert!(keys.starts_with(want), "{selector}: {keys:?}");
	}
}

/// A page pulled off from the left edge goes back only once it slid out: what
/// the program is asked then is still the finger's, also when the link is lost
/// as it slides. The page stays where it was.
#[test]
fn an_edge_swipe_back_is_dropped_with_the_link() {
	let recording = include_str!("../../../goldens/fixtures/omp-rewind.jsonl");
	let fork = super::messages(recording, None, Some(&"s:2#4".parse().expect("a frame")))
		.expect("a recording");
	let mut screen = crate::view::stage::tests::surface_screen();
	for (_, bytes) in fork {
		screen.feed(&bytes);
	}
	let mut chat = Chat::showing(true, screen);
	let gestures = STALE.map(|(before, during)| (before, during, 0));
	for (before, during, after) in gestures.into_iter().chain([(0, 0, 2), (0, 0, 0)]) {
		(0..before).for_each(|_| chat.turn());
		let at = chat.at("#tn-ph-edge");
		chat.down(at);
		chat.drag(at + Vec2::new(40.0, 0.0));
		(0..during).for_each(|_| chat.turn());
		chat.drag(at + Vec2::new(320.0, 0.0));
		chat.up(at + Vec2::new(320.0, 0.0));
		(0..after).for_each(|_| chat.turn());
		if (before + during) % 2 == 1 {
			chat.turn();
		}
		(0..10).for_each(|_| chat.frame());
		let live = before + during + after == 0;
		let want: &[u8] = if live { b"\x1b" } else { b"" };
		assert_eq!(chat.said().0, want, "{before}, {during}, {after}");
		let panel = chat.app.regions.panel;
		let left = chat.app.ui.rect_now(panel).raw().x;
		assert!(left.abs() < 1.0, "the page is back at {left}: {before}, {during}, {after}");
	}
}

/// The phone's agent pill, in the top bar, opens no hub of what the program
/// shows after a loss.
#[test]
fn the_agent_pill_is_dropped_with_the_link() {
	let recording = include_str!("../../../goldens/fixtures/phone-agents-inside.jsonl");
	let mut screen = crate::view::stage::tests::surface_screen();
	screen.feed(&super::recorded(recording));
	let mut chat = Chat::showing(true, screen);
	for (before, during) in STALE {
		let got = chat.click(".ph-agent", before, during);
		assert_eq!(got, (Vec::new(), Vec::new()), "{before}, {during}");
	}
	assert_eq!(chat.click(".ph-agent", 0, 0).1, ["action"], "the link is up");
}

/// A subagent's Kill runs in the hub it asked for, not in one opened for
/// something else after a loss, also one that came and went between two frames.
#[test]
fn a_kill_does_not_wait_for_a_hub_opened_after_a_loss() {
	let feed = |chat: &mut Chat, ops: &Value, s: u32| {
		let pane = chat.app.session.focus_id().expect("a pane");
		let p = chat.app.session.pane_mut(pane).expect("the pane");
		let frame = json!({"sf": "s1", "s": s, "ops": ops});
		let term = p.term.as_mut().expect("its terminal");
		term
			.screen_mut()
			.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
		(0..3).for_each(|_| chat.frame());
	};
	let tray = json!([["add", "tray", "dock", null, {"id": "tray", "k": "col",
	"p": {"role": "omp.tray", "hub": true}, "c": [
		{"id": "a", "k": "col", "p": {"role": "omp.tray.card", "item": "agent", "ref": "a",
			"status": "running"}},
	]}]]);
	let hub = json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
	["add", "hub", "layer", null, {"id": "hub", "k": "picker", "p": {
		"title": "Agents", "noun": "agents", "layout": "rows", "state": "ready", "tab": "agents",
		"tabs": [{"id": "agents", "label": "Agents"}, {"id": "activity", "label": "Activity"}],
		"items": [{"id": "a", "label": "a"}], "order": ["a"], "selected": "a",
	}}]]);
	for (lost, seen) in [(false, false), (true, true), (true, false)] {
		let mut chat = Chat::new(true, &tray);
		let pane = chat.app.session.focus_id().expect("a pane");
		let Tern { session, stage, .. } = &mut chat.app;
		let term = session.pane(pane).and_then(|p| p.term.as_ref());
		let view = stage
			.surfaces_only_mut(pane)
			.and_then(|views| views.live_mut(term.expect("its terminal")))
			.expect("its view");
		assert!(view.kill("a"));
		chat.frame();
		if seen {
			chat.turn();
			chat.turn();
		} else if lost {
			chat.turns.fetch_add(2, Ordering::Relaxed);
		}
		chat.said();
		feed(&mut chat, &hub, 3);
		let (_, events) = chat.said();
		assert_eq!(events.iter().any(|ev| ev == "select"), !lost, "{lost}, {seen}: {events:?}");
	}
}

/// Clear, confirmed on the phone, erases nothing once the link was lost since
/// the press; the shortcut, with no press, not while it is.
#[test]
fn clear_is_dropped_with_the_link() {
	let mut chat = Chat::shell(Settings::default(), true);
	for (before, during) in STALE.into_iter().chain([(0, 0)]) {
		Command::Clear.run(&mut chat.app);
		(0..5).for_each(|_| chat.frame());
		let (keys, _) = chat.click(".ta-cf-act", before, during);
		let want: &[u8] = if before + during == 0 { b"\x0c" } else { b"" };
		assert_eq!(keys, want, "{before}, {during}");
		(0..5).for_each(|_| chat.frame());
	}

	let mut chat = Chat::shell(Settings::default(), false);
	chat.turn();
	Command::Clear.run(&mut chat.app);
	chat.turn();
	assert_eq!(chat.said().0, b"", "pressed while it is lost");
	Command::Clear.run(&mut chat.app);
	assert_eq!(chat.said().0, b"\x0c", "the link is up");
}

#[test]
fn a_local_shell_can_still_clear_and_restart() {
	let (mut chat, _, asked) = Chat::with_daemon(true);
	let pane = chat.app.session.focus_id().expect("a local shell");
	Command::Clear.run(&mut chat.app);
	Command::Restart.run(&mut chat.app);
	assert!(asked.lock().contains(&Request::Clear { pane }));
	assert_eq!(restarts(&asked), 1);
	crate::view::term_run::restart(&mut chat.app, pane);
	assert_eq!(restarts(&asked), 1, "its ended bar's Restart shell");
}

/// How often a host was asked to restart a pane since the last call.
fn restarts(asked: &Sent) -> usize {
	std::mem::take(&mut *asked.lock())
		.iter()
		.filter(|r| matches!(r, Request::RestartPane { .. }))
		.count()
}

/// Restart ends no program that runs there only after a loss.
#[test]
fn restart_is_dropped_with_the_link() {
	let (mut chat, _, asked) = Chat::on_host();
	chat.turn();
	Command::Restart.run(&mut chat.app);
	chat.turn();
	assert_eq!(restarts(&asked), 0, "while it is lost");
	Command::Restart.run(&mut chat.app);
	assert_eq!(restarts(&asked), 1, "the link is up");
}

/// Nor do Restart on an ended pane's card, Return on it, Restart shell on the
/// phone or a tab's new limits: another window may have started a program there
/// meanwhile.
#[test]
fn an_ended_pane_is_not_restarted_across_a_loss() {
	let (mut chat, _, asked) = Chat::on_host();
	let pane = chat.app.session.focus_id().expect("the host's pane");
	let tab = chat.app.session.tab_of(pane).expect("its tab");
	let tab = chat.app.session.tabs[tab].id;
	// As its exit leaves it: what it showed stays, with no program.
	let end = |chat: &mut Chat| {
		let p = chat.app.session.pane_mut(pane).expect("the pane");
		if let Some(term) = p.term.take() {
			p.ended = Some(term);
		}
		p.exited = Some(1);
		(0..5).for_each(|_| chat.frame());
		restarts(&asked);
	};
	let enter = |chat: &mut Chat| {
		chat.input(InputEvent::KeyDown {
			key:      stencil_ui::Key::Enter,
			mods:     Modifiers::default(),
			repeat:   false,
			physical: Default::default(),
		});
	};
	let bar = |chat: &mut Chat| crate::view::term_run::restart(&mut chat.app, pane);
	let mut mib = 1024;
	let mut limit = |chat: &mut Chat| {
		mib += 1024;
		let memory_mib = std::num::NonZeroU32::new(mib);
		let limits = crate::limits::Limits { memory_mib, cpus: None };
		crate::view::guard::limit(&mut chat.app, tab, limits);
	};
	let button = ".tn-card .btn:not(.quiet)";
	type Route<'a> = (&'a str, &'a mut dyn FnMut(&mut Chat));
	let routes: [Route<'_>; 3] =
		[("Return", &mut { enter }), ("the phone's bar", &mut { bar }), ("limits", &mut limit)];

	let mut lost = Vec::new();
	for (before, during) in STALE {
		end(&mut chat);
		chat.click(button, before, during);
		lost.push(("the card", restarts(&asked)));
	}
	end(&mut chat);
	chat.click(button, 0, 0);
	let mut live = vec![("the card", restarts(&asked))];
	for (route, act) in routes {
		end(&mut chat);
		chat.turn();
		act(&mut chat);
		chat.turn();
		lost.push((route, restarts(&asked)));
		end(&mut chat);
		act(&mut chat);
		live.push((route, restarts(&asked)));
	}
	assert!(lost.iter().all(|(_, n)| *n == 0), "across a loss: {lost:?}");
	assert!(live.iter().all(|(_, n)| *n == 1), "the link is up: {live:?}");
}

/// A drag of a slider that asks for each step stops telling its program once
/// the link was lost under it, though the button is still down.
#[test]
fn a_slider_dragged_across_a_loss_says_nothing_more() {
	let ops = json!([["add", "vol", "dock", null, {"id": "vol", "k": "slider", "p": {
		"min": 0, "max": 100, "value": 50, "input": true, "label": "Volume",
	}}]]);
	for lost in [false, true] {
		let mut chat = Chat::new(false, &ops);
		let at = chat.at("[data-id='vol'] .sf-slider-track, [data-id='vol'] [role='slider']");
		chat.down(at);
		chat.frame();
		chat.said();
		if lost {
			chat.turn();
			chat.turn();
		}
		chat.drag(at + Vec2::new(40.0, 0.0));
		chat.frame();
		let (_, moved) = chat.said();
		chat.up(at + Vec2::new(40.0, 0.0));
		let (_, let_go) = chat.said();
		assert_eq!(moved.is_empty(), lost, "{moved:?}");
		assert_eq!(let_go.is_empty(), lost, "{let_go:?}");
	}
}

/// A card thrown across a loss does not act once it flew off, and comes back.
#[test]
fn a_card_thrown_across_a_loss_does_nothing() {
	let ops = json!([["add", "card", "main", null, {"id": "card", "k": "col", "p": {
		"actions": {"swipe": {"left": "no", "right": "yes"}},
	}, "c": [{"id": "body", "k": "text", "p": {"text": "Follow the system?"}}]}]]);
	for lost in [true, false] {
		let mut chat = Chat::new(false, &ops);
		let at = chat.at("[data-id='body']");
		chat.down(at);
		chat.drag(at + Vec2::new(40.0, 0.0));
		if lost {
			chat.turn();
			chat.turn();
		}
		chat.drag(at + Vec2::new(300.0, 0.0));
		chat.up(at + Vec2::new(300.0, 0.0));
		for _ in 0..30 {
			chat.frame();
		}
		let (_, events) = chat.said();
		assert_eq!(events.is_empty(), lost, "{events:?}");
		let thrown = chat.app.ui.query_all(".sf-thrown").expect("a selector");
		assert!(thrown.is_empty(), "it is back (lost: {lost})");
	}
}

/// Fingers that began to swipe a carousel before a loss move no slide of the
/// program's after it: two that scroll, or three that never do.
#[test]
fn a_trackpad_swipe_across_a_loss_moves_no_slide() {
	let slide =
		|n: usize| json!({"id": format!("i{n}"), "k": "text", "p": {"text": format!("Slide {n}")}});
	let ops = json!([["add", "deck", "main", null, {"id": "deck", "k": "carousel",
		"p": {"index": 0}, "c": [slide(0), slide(1), slide(2)]}]]);
	for (three, lost) in [(false, true), (false, false), (true, true), (true, false)] {
		let mut chat = Chat::new(false, &ops);
		let Vec2 { x, y } = chat.at("[data-id='i0']");
		let step = |chat: &mut Chat, dx: f32, phase| {
			chat.input(if three {
				// Where the fingers go, not what they scroll.
				InputEvent::FingerSwipe { x, y, dx: -dx, dy: 0.0, phase }
			} else {
				InputEvent::Wheel {
					x,
					y,
					dx,
					dy: 0.0,
					precise: true,
					phase,
					momentum: ScrollPhase::None,
					mods: Modifiers::default(),
				}
			});
		};
		step(&mut chat, if three { 0.0 } else { 10.0 }, ScrollPhase::Began);
		for _ in 0..4 {
			step(&mut chat, 60.0, ScrollPhase::Changed);
		}
		if lost {
			chat.turn();
			chat.turn();
		}
		step(&mut chat, 60.0, ScrollPhase::Changed);
		step(&mut chat, 0.0, ScrollPhase::Ended);
		chat.frame();
		let (_, events) = chat.said();
		assert_eq!(events.is_empty(), lost, "three fingers: {three}: {events:?}");
	}
}

/// Every finger is judged by its own press: one that went down before a loss
/// does nothing, though another came down after it.
#[test]
fn a_tap_that_spans_a_loss_is_dropped_beside_a_newer_one() {
	let button = |id: &str| {
		json!({"id": id, "k": "button", "p": {
			"role": format!("test.{id}"), "text": id, "actions": {"click": id},
		}})
	};
	let ops = json!([["add", "extra", "dock", null, {"id": "extra", "k": "col",
		"c": [button("old"), button("new")]}]]);
	let mut chat = Chat::new(true, &ops);
	let finger = |id| Pointer { id, kind: PointerType::Touch, ..Pointer::MOUSE };
	let (old, new) = (chat.at("[data-id='old']"), chat.at("[data-id='new']"));
	chat.press(old, finger(1), PointerButton::Primary);
	chat.turn();
	chat.turn();
	chat.press(new, finger(2), PointerButton::Primary);
	chat.release(old, finger(1), PointerButton::Primary);
	assert_eq!(chat.said(), (Vec::new(), Vec::new()), "the older press");
	chat.release(new, finger(2), PointerButton::Primary);
	assert_eq!(chat.said().1, ["action"], "the newer one");
}

/// A surface's context menu lies on the window, outside the pane's grid.
#[test]
fn a_menu_row_picked_across_a_loss_does_nothing() {
	let ops = json!([["add", "job", "main", null, {"id": "job", "k": "text",
		"p": {"text": "api", "actions": {"menu": ["restart"]}}}]]);
	for (before, during) in STALE.into_iter().chain([(0, 0)]) {
		let mut chat = Chat::new(false, &ops);
		let at = chat.at("[data-id='job']");
		chat.press(at, Pointer::MOUSE, PointerButton::Secondary);
		chat.release(at, Pointer::MOUSE, PointerButton::Secondary);
		(0..5).for_each(|_| chat.frame());
		chat.said();
		let (_, events) = chat.click(".mi[role='menuitem']", before, during);
		let live = before + during == 0;
		assert_eq!(events, if live { vec!["action"] } else { Vec::new() }, "{before}, {during}");
	}
}

/// The phone's Stop pill and the rows it opens interrupt what runs now, not
/// what runs once a lost link is back; a key typed meanwhile is still written,
/// for the link to hold.
#[test]
fn stop_is_dropped_with_the_link_and_typing_is_not() {
	let mut chat = Chat::shell(Settings::default(), true);
	let pane = chat.app.session.focus_id().expect("a pane");
	chat
		.app
		.session
		.pane_mut(pane)
		.expect("the pane")
		.commands
		.running =
		Some(crate::session::Running { line: "make".into(), started: web_time::Instant::now() });
	(0..5).for_each(|_| chat.frame());
	chat.said();
	for (before, during) in STALE {
		let (keys, _) = chat.click(".ta-stop-pill", before, during);
		assert_eq!(keys, b"", "{before}, {during}");
	}
	assert_eq!(chat.click(".ta-stop-pill", 0, 0).0, b"\x03", "the link is up");

	chat.turn();
	chat.app.stage.lend_terms(&mut chat.app.session);
	crate::view::extrakeys::press_key(&mut chat.app, stencil_ui::Key::Char('a'));
	deliver(&mut chat.app);
	assert_eq!(chat.said().0, b"a", "typed while it is lost");
}

/// What the elements matching `selector` say of being checked.
fn checked(chat: &Chat, selector: &str) -> Vec<bool> {
	let ui = &chat.app.ui;
	let nodes = ui.query_all(selector).expect("a selector");
	nodes
		.into_iter()
		.map(|n| {
			let on = ui.attr(n, "aria-checked");
			on.and_then(|v| v.text()).as_deref() == Some("true")
		})
		.collect()
}

/// The events named `ev` the program was sent since the last call.
fn told(chat: &Chat, ev: &str) -> Vec<Value> {
	let mut events: Vec<Value> = chat
		.sent
		.drain()
		.filter(|bytes| bytes.starts_with(b"\x1b_tsp;"))
		.flat_map(|bytes| captured_events(&bytes))
		.collect();
	events.retain(|event| event["ev"] == ev);
	events
}

/// A radio picked across a loss gives way to the one the program heard was
/// picked before it, though the document still names another, and the form says
/// so.
#[test]
fn a_dropped_radio_gives_way_to_the_pick_heard_before() {
	let radio = |value: &str, on: bool| {
		json!({"id": value, "k": "el", "p": {
			"tag": "input", "type": "radio", "name": "size", "value": value, "checked": on,
		}})
	};
	let ops = json!([["add", "form", "main", null, {"id": "form", "k": "el", "p": {"tag": "form"},
	"c": [radio("s", true), radio("m", false), radio("l", false),
		{"id": "go", "k": "button", "p": {"text": "Create", "actions": {"click": "create"}}},
	]}]]);
	let mut chat = Chat::new(false, &ops);
	let click = |chat: &mut Chat, id: &str, before, during| {
		chat.click(&format!("[data-id='{id}']"), before, during);
		chat.frame();
		checked(chat, "[data-id='form'] [role='radio']")
	};
	for (before, during) in STALE {
		assert_eq!(click(&mut chat, "m", before, during), [true, false, false], "none heard");
	}
	assert_eq!(click(&mut chat, "l", 0, 0), [false, false, true]);
	for (before, during) in STALE {
		for id in ["m", "s"] {
			let now = click(&mut chat, id, before, during);
			assert_eq!(now, [false, false, true], "{id}: {before}, {during}");
		}
	}
	let spots = ["m", "s"].map(|id| chat.at(&format!("[data-id='{id}']")));
	for (before, during) in STALE {
		assert_eq!(chat.click_at_once(&spots, before, during).1, [""; 0]);
		let now = checked(&chat, "[data-id='form'] [role='radio']");
		assert_eq!(now, [false, false, true], "two at once: {before}, {during}");
	}
	let at = chat.at("[data-id='go']");
	chat.down(at);
	chat.up(at);
	assert_eq!(told(&chat, "action")[0]["values"], json!({"size": "l"}));
}

/// A check or radio row picked in a menu across a loss shows what the program
/// last heard again, and the next pick asks for the change anew.
#[test]
fn a_dropped_menu_check_is_taken_back() {
	let rows = json!([
		{"id": "follow", "label": "Follow output", "checked": false},
		{"id": "s", "label": "Small", "radio": "size", "checked": true},
		{"id": "m", "label": "Medium", "radio": "size"},
		{"id": "l", "label": "Large", "radio": "size"},
	]);
	let menu = json!({"id": "it", "k": "menu", "p": {"text": "View", "items": &rows}});
	let bar = json!({"id": "it", "k": "menubar", "p": {
		"menus": [{"id": "view", "label": "View", "items": &rows}],
	}});
	for (node, title) in [(menu, ".sf-menu-trigger"), (bar, ".sf-mb-title")] {
		let mut chat = Chat::new(false, &json!([["add", "it", "main", null, node]]));
		let pick = |chat: &mut Chat, act: &str, before, during| {
			chat.click(title, 0, 0);
			(0..3).for_each(|_| chat.frame());
			(0..before).for_each(|_| chat.turn());
			let at = chat.at(&format!("[data-id='it'] [data-act='{act}']"));
			chat.down(at);
			(0..during).for_each(|_| chat.turn());
			chat.up(at);
			if (before + during) % 2 == 1 {
				chat.turn();
			}
			(0..3).for_each(|_| chat.frame());
			let sent: Vec<bool> = told(chat, "action")
				.iter()
				.map(|event| event["checked"].as_bool().expect("its new state"))
				.collect();
			(sent, checked(chat, "[data-id='it'] .sf-menu-item"))
		};
		let was = vec![false, true, false, false];
		for (before, during) in STALE {
			for act in ["follow", "m"] {
				let got = pick(&mut chat, act, before, during);
				assert_eq!(got, (vec![], was.clone()), "{title} {act}: {before}, {during}");
			}
		}
		assert_eq!(pick(&mut chat, "follow", 0, 0), (vec![true], vec![true, true, false, false]));
		let heard = vec![true, false, false, true];
		assert_eq!(pick(&mut chat, "l", 0, 0), (vec![true], heard.clone()));
		for (before, during) in STALE {
			for act in ["follow", "m"] {
				let got = pick(&mut chat, act, before, during);
				assert_eq!(got, (vec![], heard.clone()), "{title} {act}: {before}, {during}");
			}
		}
		// Two picks, the menu opened again between them, before a frame.
		for acts in [["follow", "follow"], ["m", "s"]] {
			for (before, during) in STALE {
				chat.click(title, 0, 0);
				(0..3).for_each(|_| chat.frame());
				let [first, second] =
					acts.map(|act| chat.at(&format!("[data-id='it'] [data-act='{act}']")));
				let spots = [first, chat.at(title), second];
				assert_eq!(chat.click_at_once(&spots, before, during).1, [""; 0]);
				let now = checked(&chat, "[data-id='it'] .sf-menu-item");
				assert_eq!(now, heard, "{title} {acts:?}: {before}, {during}");
			}
		}
	}
}

/// A slider dragged across a loss keeps the steps its program heard before it,
/// and the value of an earlier drag.
#[test]
fn a_dropped_drag_goes_back_to_the_step_heard_last() {
	let ops = json!([["add", "vol", "main", null, {"id": "vol", "k": "slider", "p": {
		"min": 0, "max": 100, "value": 0, "input": true, "label": "Volume",
	}}]]);
	let now = |chat: &Chat| {
		let ui = &chat.app.ui;
		let thumb = ui
			.query_all("[data-id='vol'] .lo[role='slider']")
			.expect("a selector")[0];
		let value = ui.attr(thumb, "aria-valuenow").expect("its value");
		value
			.text()
			.expect("a text")
			.parse::<f64>()
			.expect("a number")
	};
	let mut chat = Chat::new(false, &ops);
	let at = chat.at("[data-id='vol'] .sf-slider-track");
	for moved in [false, true] {
		chat.down(at);
		chat.frame();
		chat.drag(at + Vec2::new(-60.0, 0.0));
		chat.frame();
		let heard = told(&chat, "input");
		let heard = heard.last().expect("its steps")["value"].as_f64();
		chat.turn();
		chat.turn();
		if moved {
			chat.drag(at + Vec2::new(60.0, 0.0));
			chat.frame();
		}
		chat.up(at + Vec2::new(60.0, 0.0));
		chat.frame();
		assert_eq!(told(&chat, "change"), [json!(null); 0]);
		assert_eq!(Some(now(&chat)), heard, "moved after the loss: {moved}");
	}
	let kept = now(&chat);
	for (before, during) in STALE {
		chat.click("[data-id='vol'] .sf-slider-track", before, during);
		chat.frame();
		assert_eq!(now(&chat), kept, "{before}, {during}");
	}
}

/// Controls that show a change before the program answers it, each as the ops
/// drawing it as `it` and what a click on it hits.
fn controls() -> Vec<(Value, &'static str)> {
	let slide =
		|n: usize| json!({"id": format!("i{n}"), "k": "text", "p": {"text": format!("Slide {n}")}});
	[
		(json!({"k": "switch", "p": {"label": "Fast", "on": false}}), "[role='switch']"),
		(json!({"k": "el", "p": {"tag": "input", "type": "checkbox"}}), "[data-id='it']"),
		(json!({"k": "slider", "p": {"min": 0, "max": 100, "value": 0}}), ".sf-slider-track"),
		(
			json!({"k": "pager", "p": {"page": 1, "size": 10, "total": 50}}),
			"[data-id='it'] [role='button']:not([aria-disabled='true'])",
		),
		(
			json!({"k": "carousel", "p": {"index": 0, "variant": "arrows"},
				"c": [slide(0), slide(1), slide(2)]}),
			".sf-carousel-arrow.next",
		),
		(
			json!({"k": "message", "p": {"author": "Ada", "text": "Hi",
				"reactions": [{"text": "+1", "count": 1}]}}),
			".sf-msg-react",
		),
		(
			json!({"k": "prefs", "p": {"title": "Settings", "page": "p",
				"pages": [{"id": "p", "label": "Page"}],
			"sections": [{"id": "s", "page": "p", "rows": [
				{"id": "r", "label": "Row", "control": {"k": "switch", "on": false}},
			]}]}}),
			".pf-sw",
		),
	]
	.into_iter()
	.map(|(mut node, selector)| {
		node["id"] = json!("it");
		let ops = if node["k"] == "prefs" {
			json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
				["add", "it", "layer", null, node]])
		} else {
			json!([["add", "it", "main", null, node]])
		};
		(ops, selector)
	})
	.collect()
}

/// What the control `it` of [`controls`] says and shows as its value.
fn look(chat: &Chat) -> (String, Vec<String>) {
	let ui = &chat.app.ui;
	let root = ui.query_all("[data-id='it']").expect("a selector")[0];
	let states = ui
		.query_all("[data-id='it'], [data-id='it'] *")
		.expect("a selector")
		.into_iter()
		.flat_map(|n| ["aria-checked", "aria-valuenow", "checked"].map(|name| ui.attr(n, name)))
		.flatten()
		.filter_map(|value| value.text().map(|text| text.into_owned()))
		.collect();
	(ui.text_content(root), states)
}

/// A control shows what the program knows again once its change was dropped, so
/// that the next click asks for the change anew.
#[test]
fn a_control_whose_change_was_dropped_shows_the_programs_value() {
	for (ops, selector) in controls() {
		let mut chat = Chat::new(false, &ops);
		let was = look(&chat);
		for (before, during) in STALE {
			assert_eq!(chat.click(selector, before, during).1, [""; 0], "{selector}");
			chat.frame();
			assert_eq!(look(&chat), was, "{selector}: {before}, {during}");
		}
		assert_eq!(chat.click(selector, 0, 0).1, ["change"], "{selector}");
		assert_ne!(look(&chat), was, "{selector}: the link is up");
	}
}

/// So it does when two of its changes are dropped at once, both before the
/// program heard of any and after it heard of one.
#[test]
fn a_control_with_two_changes_dropped_at_once_shows_the_programs_value() {
	for (ops, selector) in controls() {
		let mut chat = Chat::new(false, &ops);
		for heard in [false, true] {
			// A settings row always draws the document's value, which this program
			// does not change.
			if heard && !selector.starts_with(".pf-") {
				assert_eq!(chat.click(selector, 0, 0).1, ["change"], "{selector}");
			}
			let was = look(&chat);
			let spots = [chat.at(selector); 2];
			for (before, during) in STALE {
				let got = chat.click_at_once(&spots, before, during);
				assert_eq!(got.1, [""; 0], "{selector}: {before}, {during}");
				assert_eq!(look(&chat), was, "{selector}: {before}, {during}, {heard}");
			}
		}
		// The second click on a slider's track is where its thumb already is.
		let changes = if selector == ".sf-slider-track" { 1 } else { 2 };
		let mut chat = Chat::new(false, &ops);
		let spots = [chat.at(selector); 2];
		let (_, events) = chat.click_at_once(&spots, 0, 0);
		assert_eq!(events, vec!["change"; changes], "{selector}: the link is up");
	}
}

/// Attribute `name` of the elements matching `selector`.
fn attrs(chat: &Chat, selector: &str, name: &str) -> Vec<String> {
	let ui = &chat.app.ui;
	let nodes = ui.query_all(selector).expect("a selector");
	nodes
		.into_iter()
		.filter_map(|n| Some(ui.attr(n, name)?.text()?.into_owned()))
		.collect()
}

/// The program draws `ops`.
fn draws(chat: &mut Chat, ops: &Value) {
	let frame = json!({"sf": "s1", "s": 3, "ops": ops});
	let pane = chat.app.session.focus_id().expect("a pane");
	let pane = chat.app.session.pane_mut(pane).expect("the pane");
	let term = pane.term.as_mut().expect("its terminal");
	term
		.screen_mut()
		.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
	(0..3).for_each(|_| chat.frame());
}

/// Clicks across a loss leave what `shown` reads at the program's `was`, then
/// at `heard` once a click on `hear` reached it as `ev`, then at `now` once
/// the program drew `ops` itself. `other` is what they click.
fn shows_what_was_heard(
	chat: &mut Chat,
	shown: impl Fn(&Chat) -> Vec<String>,
	[hear, other]: [&str; 2],
	ev: &str,
	[was, heard, now]: [&str; 3],
	ops: &Value,
) {
	let dropped = |chat: &mut Chat, want: &str| {
		for (before, during) in STALE {
			assert_eq!(chat.click(other, before, during).1, [""; 0], "{other}");
			chat.frame();
			assert_eq!(shown(chat), [want], "{other}: {before}, {during}");
		}
	};
	assert_eq!(shown(chat), [was]);
	dropped(chat, was);
	assert_eq!(chat.click(hear, 0, 0).1, [ev]);
	assert_eq!(shown(chat), [heard]);
	dropped(chat, heard);
	draws(chat, ops);
	assert_eq!(shown(chat), [now]);
	dropped(chat, now);
}

/// The model switcher's thinking slider goes back to the step heard last.
#[test]
fn a_dropped_level_goes_back_to_the_step_heard_last() {
	let level = |value: &str| {
		let step = |id: &str| json!({"id": id, "label": id});
		json!({"label": "Thinking", "value": value,
			"steps": [step("low"), step("medium"), step("high"), step("max")]})
	};
	let ops = json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
	["add", "pk", "layer", null, {"id": "pk", "k": "picker", "p": {
		"title": "Models", "noun": "models", "size": "lg", "layout": "rows", "state": "ready",
		"items": [{"id": "a", "label": "Alpha"}], "order": ["a"], "selected": "a",
		"level": level("low"),
	}}]]);
	shows_what_was_heard(
		&mut Chat::new(false, &ops),
		|chat| attrs(chat, ".pk-lv-track", "aria-valuetext"),
		[".pk-lv-tick:nth-child(2)", ".pk-lv-tick:nth-child(1)"],
		"action",
		["low", "high", "max"],
		&json!([["set", "pk", {"level": level("max")}]]),
	);
}

/// The thinking stops of the phone's model sheet, which act through the
/// composer's effort chip, light the level heard last.
#[test]
fn a_dropped_thinking_stop_gives_way_to_the_level_heard_last() {
	let ops = json!([
		["add", "main", "s1", null, {"id": "main", "k": "col"}],
		["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "k", "k": "col", "p": {"role": "omp.editor"}, "c": [
				{"id": "bar", "k": "row", "p": {"role": "omp.composer.bar"}, "c": [
					{"id": "fx", "k": "row", "p": {
						"role": "omp.composer.effort", "actions": {"click": "thinking.cycle"},
					}, "c": [{"id": "fx/g", "k": "effort", "p": {"level": "high"}}]},
				]},
			]},
		]}],
	]);
	let sheet = json!([
		["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
		["add", "pk", "layer", null, {"id": "pk", "k": "picker", "p": {
			"title": "Models", "noun": "models", "size": "lg", "layout": "rows", "state": "ready",
			"items": [{"id": "a", "label": "Alpha"}], "order": ["a"], "selected": "a",
		}}],
	]);
	let open = json!({"id": "s1", "mode": "inline", "role": "omp.session"});
	let mut screen = surface_screen();
	screen.feed(format!("\x1b_tsp;o;{open}\x1b\\").as_bytes());
	for (seq, ops) in [(1, ops), (2, sheet)] {
		let frame = json!({"sf": "s1", "s": seq, "ops": ops});
		screen.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
	}
	shows_what_was_heard(
		&mut Chat::showing(true, screen),
		|chat| attrs(chat, ".pk-stop[aria-checked='true']", "data-v"),
		[".pk-stop[data-v='low']", ".pk-stop[data-v='medium']"],
		"action",
		["high", "low", "off"],
		&json!([["set", "fx/g", {"level": "off"}]]),
	);
}

/// A navigation bar marks the item heard last, whether an item was picked
/// across the loss or a row of an item's menu.
#[test]
fn a_dropped_nav_pick_gives_way_to_the_item_heard_last() {
	let item = |id: &str| json!({"id": id, "label": id});
	let ops = json!([["add", "it", "main", null, {"id": "it", "k": "nav", "p": {
		"active": "home", "items": [item("home"), item("docs"), item("blog"), item("shop"),
			{"id": "more", "label": "more", "items": [item("team")]}],
	}}]]);
	let shown = |chat: &Chat| attrs(chat, ".sf-nav-item.on", "data-item");
	let mut chat = Chat::new(false, &ops);
	for (before, during) in STALE {
		chat.click("[data-item='more']", 0, 0);
		(0..3).for_each(|_| chat.frame());
		let got = chat.click("[data-id='it'] [data-act='team']", before, during);
		assert_eq!(got.1, [""; 0], "{before}, {during}");
		chat.frame();
		assert_eq!(shown(&chat), ["home"], "{before}, {during}");
	}
	shows_what_was_heard(
		&mut chat,
		shown,
		["[data-item='docs']", "[data-item='blog']"],
		"select",
		["home", "docs", "shop"],
		&json!([["set", "it", {"active": "shop"}]]),
	);
}

/// A click on a picker's row that was dropped is not the first of two: the
/// next one selects. One the program heard still is.
#[test]
fn a_dropped_row_click_does_not_make_the_next_one_activate() {
	let ops = json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}],
	["add", "pk", "layer", null, {"id": "pk", "k": "picker", "p": {
		"title": "Models", "noun": "models", "size": "lg", "layout": "rows", "state": "ready",
		"items": [{"id": "a", "label": "Alpha"}, {"id": "b", "label": "Beta"},
			{"id": "c", "label": "Gamma"}],
		"order": ["a", "b", "c"], "selected": "a",
	}}]]);
	let [b, c] = ["[data-id='pk'] [data-v='b']", "[data-id='pk'] [data-v='c']"];
	for (before, during) in STALE {
		let mut chat = Chat::new(false, &ops);
		assert_eq!(chat.click(b, before, during).1, [""; 0]);
		assert_eq!(chat.click(b, 0, 0).1, ["select"], "{before}, {during}");
		assert_eq!(chat.click(c, before, during).1, [""; 0]);
		assert_eq!(chat.click(b, 0, 0).1, ["activate"], "{before}, {during}");
	}
}
