//! Whether a tap or click on one of Tern's own controls may still act on a
//! pane's program ([`reach`]).
//!
//! What is typed or pasted while a remote pane's link is lost waits for it. A
//! control that writes for the user (Stop, Clear, a menu's action, Back)
//! must not: by the time the link is back, something else may run there. So
//! every press keeps which stretch of each remote link it began in
//! ([`Terminal::link_epoch`]), wherever in the window it lands, and what its
//! release asks for goes nowhere once that link was lost since. One that
//! starts a program on a host, in a pane yet to come, asks for the host's
//! link instead ([`reach_host`]).
//!
//! Gestures on a pane's own grid are the grid's to judge
//! ([`stencil_termview::Grid::take_stale_gesture`]).

use stencil_term::Terminal;
use stencil_ui::{Document, Event, EventKind};

use super::Tern;
use crate::session::{
	Session,
	hosts::{self, HostId},
};

/// The presses under way, and the one whose release is being acted on.
#[derive(Default)]
pub struct Presses {
	down:     Vec<Press>,
	/// Until the queue that holds the release's actions is drained
	/// ([`Tern::drain_deferred`]): a key, a timer or a notification later is
	/// no part of it.
	released: Option<Press>,
}

/// A press: its pointer, and the link's stretch of every remote pane and
/// host at the time.
#[derive(Clone)]
pub(super) struct Press {
	pointer: u32,
	links:   Vec<(u64, Option<u64>)>,
	hosts:   Vec<(HostId, Option<u64>)>,
}

impl Presses {
	/// The release's actions have run.
	pub(super) fn settled(&mut self) {
		self.released = None;
	}
}

/// The press whose release is being acted on, for what the release asks for
/// only later, after an animation ([`as_released`]).
pub(super) fn released(app: &Tern) -> Option<Press> {
	app.input.presses.released.clone()
}

/// Runs `act`, put off since the release of `press`, as a part of that
/// release.
pub(super) fn as_released<R>(
	app: &mut Tern,
	press: Option<Press>,
	act: impl FnOnce(&mut Tern) -> R,
) -> R {
	let other = std::mem::replace(&mut app.input.presses.released, press);
	let done = act(app);
	app.input.presses.released = other;
	done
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
				let hosts = session
					.hosts()
					.iter()
					.filter(|host| !hosts::on_this_machine(host.id))
					.map(|host| (host.id, client_epoch(host.link.client())))
					.collect();
				down.push(Press { pointer, links: links(session), hosts });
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

/// The stretch host `host`'s link is in; `None` while it is lost, or was
/// never up. This machine's is never lost.
pub(super) fn host_epoch(session: &Session, host: HostId) -> Option<u64> {
	if hosts::on_this_machine(host) {
		return Some(0);
	}
	client_epoch(session.host(host)?.link.client())
}

fn client_epoch(client: Option<&crate::daemon::client::Client>) -> Option<u64> {
	let client = client?;
	(!client.holds_input()).then(|| client.epoch())
}

/// Whether a control may start a program on host `host` for the user, or a
/// pane's anew: not while its link is lost, nor when it was since the press
/// whose release is being acted on.
pub(super) fn reach_host(app: &Tern, host: HostId) -> bool {
	let now = host_epoch(&app.session, host);
	let pressed = app.input.presses.released.as_ref().and_then(|press| {
		press
			.hosts
			.iter()
			.find(|(id, _)| *id == host)
			.map(|(_, epoch)| *epoch)
	});
	now.is_some() && pressed.is_none_or(|epoch| epoch == now)
}

/// Restarts pane `id`'s ended program for the user, or connects its host
/// again when this window has no connection to it ([`Session::retry`]).
///
/// The program may have been restarted elsewhere while the link was lost, so a
/// restart, unlike the reconnect, needs its host in reach ([`reach_host`]);
/// false when it was not.
pub(super) fn retry(app: &mut Tern, id: u64) -> bool {
	let retries = app.session.retry_reconnects(id) || reach_host(app, hosts::host_of(id));
	if retries {
		app.session.retry(id);
	}
	retries
}

/// Why a control that [`reach`] or [`reach_host`] refused did nothing, where
/// the user would lose track of what they asked for.
pub(super) fn out_of_reach(app: &Tern, host: HostId) -> String {
	// The host may already be back by the time the finger lifts.
	if host_epoch(&app.session, host).is_some() {
		return stencil_i18n::tr!("core.account_view.try_again").into_owned();
	}
	match app.session.host(host) {
		Some(host) => {
			stencil_i18n::tr!("cli.session_hosts.is_not_connected", name = host.name.as_str())
		},
		None => stencil_i18n::tr!("cli.session_hosts.the_host_is_not_connected").into_owned(),
	}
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
