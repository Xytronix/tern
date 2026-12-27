//! Whether a tap or click on one of Tern's own controls may still act on a
//! pane's program ([`reach`]).
//!
//! What is typed or pasted while a remote pane's link is lost waits for it. A
//! control that writes for the user (Stop, Run again, a menu's action, Back)
//! must not: by the time the link is back, something else may run there. So
//! every press keeps which stretch of each remote link it began in
//! ([`Terminal::link_epoch`]), wherever in the window it lands, and what its
//! release asks for goes nowhere once that link was lost since.
//!
//! Gestures on a pane's own grid are the grid's to judge
//! ([`stencil_termview::Grid::take_stale_gesture`]).

use stencil_term::Terminal;
use stencil_ui::{Document, Event, EventKind};

use super::Tern;
use crate::session::Session;

/// The presses under way, and the one whose release is being acted on.
#[derive(Default)]
pub struct Presses {
	down:     Vec<Press>,
	/// Until the queue that holds the release's actions is drained
	/// ([`Tern::drain_deferred`]): a key, a timer or a notification later is
	/// no part of it.
	released: Option<Press>,
}

/// A press: its pointer, and the link's stretch of every remote pane at the
/// time.
struct Press {
	pointer: u32,
	links:   Vec<(u64, Option<u64>)>,
}

impl Presses {
	/// The release's actions have run.
	pub(super) fn settled(&mut self) {
		self.released = None;
	}
}

/// Watches the window's presses, ahead of whatever handles them.
pub(super) fn install(app: &mut Tern) {
	let body = app.ui.body();
	for kind in [EventKind::PointerDown, EventKind::PointerUp, EventKind::PointerCancel] {
		app.ui.on_capture(body, kind, watch);
	}
}

fn watch(doc: &mut Document, ev: &mut Event) {
	let (kind, pointer) = (ev.kind, ev.pointer.id);
	super::defer_tracked(doc, move |app| {
		let Tern { ui, session, input, .. } = app;
		let down = &mut input.presses.down;
		let i = down.iter().position(|press| press.pointer == pointer);
		let press = i.map(|i| down.swap_remove(i));
		match kind {
			EventKind::PointerDown => {
				// One whose release never came is over too.
				down.retain(|press| ui.input().pressed_by(press.pointer));
				down.push(Press { pointer, links: links(session) });
			},
			EventKind::PointerUp => input.presses.released = press,
			_ => {},
		}
	});
}

/// The stretch every remote pane's link is in (`None`: lost), mirrors' too.
fn links(session: &Session) -> Vec<(u64, Option<u64>)> {
	session
		.panes
		.iter()
		.flat_map(|pane| {
			let mirrors = pane.tmux.iter().flat_map(|tmux| &tmux.mirrors);
			std::iter::once((pane.id, pane.term.as_ref()))
				.chain(mirrors.map(|mirror| (mirror.id, mirror.term.as_ref())))
		})
		.filter_map(|(id, term)| Some((id, term.filter(|term| term.is_remote())?.link_epoch())))
		.collect()
}

/// Pane `pane`'s terminal, for a control that writes to its program for the
/// user: `None` while its link is lost, or when it was since the press whose
/// release is being acted on.
pub(super) fn reach(app: &mut Tern, pane: u64) -> Option<&mut Terminal> {
	let pressed = app.input.presses.released.as_ref().and_then(|press| {
		press
			.links
			.iter()
			.find(|(id, _)| *id == pane)
			.map(|(_, epoch)| *epoch)
	});
	app.session
		.term_or_mirror_mut(pane)
		.filter(|term| !term.input_held() && pressed.is_none_or(|epoch| epoch == term.link_epoch()))
}
