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
use stencil_ui::{InputEvent, Modifiers, Pointer, PointerButton, ScrollPhase};

use crate::{
	session::Session,
	settings::Settings,
	view::{
		Tern, phone,
		stage::tests::{captured_events, chat_screen, deliver, frame_at},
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

	fn paste(&mut self, _: &str, _: Vec<(String, Vec<u8>)>) {}

	fn exit_status(&mut self) -> Option<i32> {
		None
	}

	fn clear(&mut self) {}
}

/// A window showing a chat on a [`Flaky`] link.
struct Chat {
	app:   Tern,
	turns: Arc<AtomicU64>,
	sent:  flume::Receiver<Vec<u8>>,
	now:   f64,
}

impl Chat {
	/// `ops` drawn over a short chat, on a phone or a desktop window.
	fn new(on_phone: bool, ops: &Value) -> Self {
		let mut screen = chat_screen(1);
		let frame = json!({"sf": "s1", "s": 2, "ops": ops});
		screen.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
		Self::showing(on_phone, screen)
	}

	fn showing(on_phone: bool, screen: stencil_term::Screen) -> Self {
		let mut app = Tern::new(Session::new(Settings::default(), std::env::temp_dir(), true));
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
			Some(Terminal::remote(screen, Flaky(tx, Arc::clone(&turns)), &Inbox::new()));
		let mut chat = Self { app, turns, sent, now: 0.0 };
		// Its arrival, and what it says of itself as it does.
		for _ in 0..10 {
			chat.frame();
		}
		chat.said();
		chat
	}

	fn frame(&mut self) {
		self.app.render();
		self.now += 100.0;
		frame_at(&mut self.app, self.now);
		deliver(&mut self.app);
	}

	/// The link is lost, or back.
	fn turn(&mut self) {
		self.turns.fetch_add(1, Ordering::Relaxed);
		self.frame();
	}

	/// The middle of the first element `selector` matches.
	fn at(&self, selector: &str) -> Vec2 {
		let node = self.app.ui.query_all(selector).expect("a selector")[0];
		self.app.ui.rect_now(node).raw().center()
	}

	fn input(&mut self, event: InputEvent) {
		self.app.stage.lend_terms(&mut self.app.session);
		self.app.ui.handle_input(event);
		self.app.stage.reclaim_terms(&mut self.app.session);
		deliver(&mut self.app);
	}

	fn down(&mut self, at: Vec2) {
		self.input(InputEvent::PointerDown {
			x:       at.x,
			y:       at.y,
			button:  PointerButton::Primary,
			clicks:  1,
			pointer: Pointer::MOUSE,
			mods:    Modifiers::default(),
		});
	}

	fn drag(&mut self, to: Vec2) {
		self.input(InputEvent::PointerMove {
			x:       to.x,
			y:       to.y,
			pointer: Pointer::MOUSE,
			mods:    Modifiers::default(),
		});
	}

	fn up(&mut self, at: Vec2) {
		self.input(InputEvent::PointerUp {
			x:       at.x,
			y:       at.y,
			button:  PointerButton::Primary,
			pointer: Pointer::MOUSE,
			mods:    Modifiers::default(),
		});
		// A frame of the document alone may come before the window's.
		self.now += 1.0;
		frame_at(&mut self.app, self.now);
		self.frame();
	}

	/// What reached the program since the last call: the keys pressed for it,
	/// and its events but those the view sends on its own.
	fn said(&self) -> (Vec<u8>, Vec<String>) {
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
	fn click(&mut self, selector: &str, before: usize, during: usize) -> (Vec<u8>, Vec<String>) {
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
const STALE: [(usize, usize); 3] = [(0, 2), (1, 1), (1, 0)];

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

/// Two fingers that began to swipe a carousel before a loss move no slide of
/// the program's after it.
#[test]
fn a_trackpad_swipe_across_a_loss_moves_no_slide() {
	let slide =
		|n: usize| json!({"id": format!("i{n}"), "k": "text", "p": {"text": format!("Slide {n}")}});
	let ops = json!([["add", "deck", "main", null, {"id": "deck", "k": "carousel",
		"p": {"index": 0}, "c": [slide(0), slide(1), slide(2)]}]]);
	for lost in [true, false] {
		let mut chat = Chat::new(false, &ops);
		let at = chat.at("[data-id='i0']");
		let step = |chat: &mut Chat, dx: f32, phase| {
			chat.input(InputEvent::Wheel {
				x: at.x,
				y: at.y,
				dx,
				dy: 0.0,
				precise: true,
				phase,
				momentum: ScrollPhase::None,
				mods: Modifiers::default(),
			});
		};
		step(&mut chat, 10.0, ScrollPhase::Began);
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
		assert_eq!(events.is_empty(), lost, "{events:?}");
	}
}
