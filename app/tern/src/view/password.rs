//! Tells of a shell command that waits for a password while Tern is in the
//! background (Password needed, `agents.notify_password`, off by default).
//!
//! What it goes by is the terminal, not words on the screen: the program
//! turned echo off as a password read does ([`Terminal::password_input`],
//! which the daemon tells windows for the lock cursor anyway) and rests right
//! after a prompt ([`stencil_term::Screen::after_prompt`]). Both must hold for
//! [`STEADY`] without any output and with Tern in the background, so a prompt
//! answered at once, a program that hides the keys while it works and going
//! from one of Tern's windows to another say nothing. What is typed is never
//! read: at such a prompt it is not on the screen, and the prompt's own text
//! is not told either.
//!
//! A lost link to a pane's daemon says nothing about its prompt: what is
//! known of it stays until the daemon says again whether the pane reads a
//! password ([`Session::password_input`]). Once the link is given up the pane
//! shows that instead of its screen, so a look at it is none at the prompt,
//! which is told of again when it still waits on the next link.
//!
//! Nor is a look at a pane scrolled back to older output one at the prompt
//! below it, until the user scrolls there, nor one at what covers the prompt
//! (a glimpse, the settings, a dialog), until that closes, nor one at a
//! command's block whose view leaves the prompt out.
//!
//! A program may keep echo off from one prompt to the next, so a look counts
//! for the prompt it was at ([`Mark`]): once the program prints on, that one
//! is answered.
//!
//! [`sync`] runs with [`super::secure`]'s, on what wakes the window already,
//! and as Tern comes to the front or leaves it; [`follow`] has it run as the
//! views scroll or are uncovered. One alarm is set while a prompt has yet to
//! rest long enough. With the setting off nothing is looked at.

use std::time::Duration;

use stencil_i18n::tr;
use stencil_term::{Capture, CaptureFormat, Terminal};
use stencil_ui::{NodeId, TimerId, gfx::Rect};
use stencil_window::system::Notification;
use web_time::Instant;

use super::{Tern, notices, reactive::defer_tracked, services::Capability};
use crate::session::{Pane, Session, notice_name};

/// How long a prompt rests before it is told of.
const STEADY: Duration = Duration::from_secs(2);
/// How long its command has run by then: one asking sooner was just typed.
const RAN: Duration = Duration::from_secs(5);

/// What a prompt under it shows through: the dim of a pane without the focus,
/// the lights along a pane's edge, the zone a drop lands in, a dragged
/// glimpse, and the cursor's trails and the flashes over a grid's cells.
const SEE_THROUGH: &str = ".tn-veil, .tn-focus, .tn-glow, .tn-zoomring, .tn-drop, \
                           .tn-pane.glimpse.lifted, .tv-fx, .tv-flashes, .tv-hitpulse";
/// What floats over the cells inside a grid's element: its own controls, the
/// chip a copy raises and what a program's surfaces put there.
const OVER_CELLS: &str =
	".tv-copied, .tv-cmd-bar, .tv-bar, .tv-back, .tv-step, .tv-dock, .tv-layer, .tv-cover";

/// What the window knows of its panes' password prompts.
#[derive(Default)]
pub struct Passwords {
	/// The commands asking for one.
	asks:  Vec<Ask>,
	/// Since when Tern is in the background, as far as [`sync`] saw.
	away:  Option<Instant>,
	/// What has [`sync`] run as the first prompt has rested, and when.
	alarm: Option<(Alarm, Instant)>,
}

/// What runs [`sync`] at a time to come.
enum Alarm {
	/// The document's timer, on a headless session's clock.
	Timer(NodeId, TimerId),
	/// A sleep that wakes the window: a document's timers fire in frames, and
	/// a window out of sight has none.
	Sleep(tokio::task::AbortHandle),
}

/// A command that asks for a password.
struct Ask {
	/// Its pane.
	pane:       u64,
	/// Which of the pane's commands it is ([`crate::session::Pane`]'s
	/// `commands.generation`).
	generation: u64,
	/// Its command line: a screen sent afresh after a lost link may show
	/// another command under the same `generation`.
	line:       String,
	/// When it started: a new link's screen has the pane's own count anew.
	started:    Instant,
	/// The prompt it rests at; `None` between two.
	prompt:     Option<Prompt>,
}

/// One password prompt.
struct Prompt {
	/// The screen as last seen ([`stencil_term::Screen::version`]).
	version: Option<u64>,
	/// Since when nothing was printed.
	since:   Instant,
	/// The user had it in sight, not just its pane before it came or
	/// scrolled back from it.
	seen:    bool,
	/// Its notification is up.
	shown:   bool,
	/// It was told of, and nobody looked at its pane since.
	told:    bool,
	/// Where the program rested when it was seen or told of.
	mark:    Option<Mark>,
}

impl Prompt {
	/// One nobody saw yet, on a screen at `version`.
	const fn new(version: Option<u64>, now: Instant) -> Self {
		Self { version, since: now, seen: false, shown: false, told: false, mark: None }
	}

	/// Whether `term`'s program went on since the prompt was seen or told of:
	/// what it rests at now, if anything, is another one.
	fn passed(&mut self, term: &Terminal) -> bool {
		let Some(mark) = &mut self.mark else {
			return false;
		};
		let screen = term.screen();
		if (mark.screen, mark.version) == (term.screen_id(), screen.version()) {
			return false;
		}
		let now = Mark::of(term);
		let passed = if mark.screen == now.screen {
			mark.printed != now.printed
		} else {
			(&mark.text, mark.cursor) != (&now.text, now.cursor)
		};
		// A resize moves the text a new link's screen is compared to.
		*mark = now;
		passed
	}
}

/// Where a program rests at a prompt.
struct Mark {
	/// The screen ([`Terminal::screen_id`]).
	screen:  u64,
	/// Its state as last compared ([`stencil_term::Screen::version`]).
	version: u64,
	/// What was printed on it by then ([`stencil_term::Screen::printed`]).
	printed: u64,
	/// The text it showed and the cursor's cell: what tells the prompt on the
	/// screen a new link brings. One of another size shows other lines, and its
	/// prompt counts as new.
	text:    String,
	cursor:  (i64, u16),
}

impl Mark {
	fn of(term: &Terminal) -> Self {
		let screen = term.screen();
		Self {
			screen:  term.screen_id(),
			version: screen.version(),
			printed: screen.printed(),
			text:    screen.capture(CaptureFormat::Text, Capture::default()),
			cursor:  screen.cursor_cell_range(),
		}
	}
}

/// Follows the panes' password prompts: posts for one that rested unseen, and
/// takes that back once it is answered, in sight or not to be told of
/// ([`may_tell`]).
pub fn sync(app: &mut Tern) {
	if !app.session.settings.agents.notify_password {
		if !app.passwords.asks.is_empty() {
			for ask in std::mem::take(&mut app.passwords.asks) {
				take_back(app, &ask);
			}
		}
		app.passwords.away = None;
		arm(app, None);
		return;
	}
	let now = stencil_time::clock::instant();
	let away = if app.session.window_focused || super::windows::any_focused(app) {
		None
	} else {
		Some(app.passwords.away.unwrap_or(now))
	};
	app.passwords.away = away;
	let sight = if app.session.window_focused {
		app.session.visible()
	} else {
		Vec::new()
	};
	let mut asks = std::mem::take(&mut app.passwords.asks);
	asks.retain(|ask| {
		let runs = app.session.password_input(ask.pane).is_none()
			|| app.session.pane(ask.pane).is_some_and(|p| {
				let running = p.commands.running.as_ref();
				p.commands.generation == ask.generation
					&& running.is_some_and(|run| run.line == ask.line)
			});
		if !runs {
			take_back(app, ask);
		}
		runs
	});
	for pane in &app.session.panes {
		if let Some(run) = &pane.commands.running
			&& pane.term.as_ref().is_some_and(Terminal::password_input)
			&& !asks.iter().any(|ask| ask.pane == pane.id)
		{
			asks.push(Ask {
				pane:       pane.id,
				generation: pane.commands.generation,
				line:       run.line.clone(),
				started:    run.started,
				prompt:     None,
			});
		}
	}
	let mut first: Option<Instant> = None;
	for ask in &mut asks {
		let in_sight = sight.contains(&ask.pane);
		if let Some(prompt) = &mut ask.prompt {
			prompt.told &= !in_sight;
		}
		let waits = app.session.password_input(ask.pane);
		match waits {
			Some(true) => {},
			Some(false) => {
				take_back(app, ask);
				ask.prompt = None;
				continue;
			},
			None if ask.prompt.is_none() => continue,
			None => {},
		}
		let screen = app.session.pane_mut(ask.pane).and_then(rested);
		// It rests anew once a lost link is back.
		let version = waits.and(screen);
		if version.is_some()
			&& let Some(prompt) = &mut ask.prompt
			&& let Some(term) = terminal(&app.session, ask.pane)
			&& prompt.passed(term)
		{
			take_back(app, ask);
			ask.prompt = None;
		}
		let prompt = ask.prompt.get_or_insert_with(|| Prompt::new(version, now));
		if in_sight && screen.is_some() && in_view(app, ask.pane) {
			if !prompt.seen
				&& let Some(term) = at_prompt(&app.session, ask.pane)
			{
				prompt.seen = true;
				prompt.mark = Some(Mark::of(term));
			}
			if std::mem::take(&mut prompt.shown) {
				app.system.remove_notification(&id(ask.pane));
			}
			continue;
		}
		if version.is_none() || version != prompt.version {
			(prompt.version, prompt.since) = (version, now);
		}
		if !may_tell(&app.session, ask.pane) {
			// Still unseen, it is told of once it may be again.
			prompt.told = false;
			if std::mem::take(&mut prompt.shown) {
				app.system.remove_notification(&id(ask.pane));
			}
			continue;
		}
		let Some(away) = away.filter(|_| waits.is_some()) else {
			continue;
		};
		if prompt.seen || prompt.told {
			continue;
		}
		let due = (prompt.since.max(away) + STEADY).max(ask.started + RAN);
		if now < due {
			first = Some(first.map_or(due, |at| at.min(due)));
			continue;
		}
		if let Some(term) = at_prompt(&app.session, ask.pane) {
			prompt.mark = Some(Mark::of(term));
			let notification = Notification {
				id: id(ask.pane),
				title: notices::command_title(notice_name(&ask.line)),
				subtitle: notices::session_name(&app.session, ask.pane),
				body: tr!("cli.inbox.waiting_for_a_password").into_owned(),
				..Notification::default()
			};
			app.system.notify(notification);
			(prompt.told, prompt.shown) = (true, true);
		}
	}
	asks.retain(|ask| ask.prompt.is_some());
	app.passwords.asks = asks;
	arm(app, first);
}

/// Runs [`sync`] once the grids followed their scroll, while a prompt nobody
/// saw yet may have come into view by it or by what covered it closing.
pub fn follow(app: &mut Tern) {
	let unseen = |ask: &Ask| ask.prompt.as_ref().is_some_and(|prompt| !prompt.seen);
	if app.session.window_focused && app.passwords.asks.iter().any(unseen) {
		sync(app);
	}
}

/// The version of `pane`'s screen; `None` while its output is being parsed.
fn rested(pane: &mut Pane) -> Option<u64> {
	let term = pane.term.as_mut()?;
	term.try_acquire().then(|| term.screen().version())
}

/// Whether the cell pane `pane`'s program is at is what shows at its place in
/// the window: neither scrolled out of the grid nor under anything else, be it
/// a glimpse, the settings or a dialog. A dim that takes the pointer counts as
/// over it: a notification too many is better than none.
///
/// What lets the pointer through is over it too, but for [`SEE_THROUGH`], and
/// so is what floats in the grid's own element ([`OVER_CELLS`]).
fn in_view(app: &Tern, pane: u64) -> bool {
	let Some((within, cell)) = place(app, pane) else {
		return false;
	};
	let ui = &app.ui;
	let inside = |node| ui.inclusive_ancestors(node).any(|n| n == within);
	// Near its top and its bottom: half a line in sight is none.
	[0.1, 0.9].into_iter().all(|part| {
		let (x, y) = (cell.x + cell.w / 2.0, cell.h.mul_add(part, cell.y));
		// The wheel's: a passive picture in picture leaves presses to its card.
		stencil_ui::paint::hits(ui, x, y)
			.wheel
			.is_some_and(inside)
			// Its whole box, also before its glass formed.
			&& !ui.passive_layer_at(x, y)
			&& stencil_ui::paint::topmost_drawn(ui, x, y, |node| {
				ui.closest(node, SEE_THROUGH).is_none()
			})
			.is_some_and(|node| inside(node) && ui.closest(node, OVER_CELLS).is_none())
	})
}

/// The viewport rectangle of the cell pane `pane`'s program is at, and the
/// element drawing it; `None` when none does. A command with a block of its
/// own ([`stencil_term::Screen::capturing`]) is at the end of that, not at the
/// grid's cursor.
fn place(app: &Tern, pane: u64) -> Option<(NodeId, Rect)> {
	let screen = terminal(&app.session, pane)?.screen();
	if let Some(key) = screen.capturing() {
		let surface = screen.surfaces().get(key)?;
		let block = surface.doc().get("main")?.children().first()?;
		let line = screen.captured_line();
		return app.stage.surfaces(pane)?.uncovered(key)?.output_end(
			&app.ui,
			surface,
			block,
			line.as_deref(),
		);
	}
	let grid = app.stage.grid(&app.ui, pane)?;
	let (row, col) = screen.cursor_cell()?;
	if !grid.cursor_in_view(screen) || !grid.row_shows(&app.ui, row, screen.display_offset()) {
		return None;
	}
	Some((grid.root(), grid.cell_rect(&app.ui, row, col, 1)?))
}

/// Pane `pane`'s terminal.
fn terminal(s: &Session, pane: u64) -> Option<&Terminal> {
	s.pane(pane)?.term.as_ref()
}

/// Pane `pane`'s terminal, if its program rests right after a prompt.
fn at_prompt(s: &Session, pane: u64) -> Option<&Terminal> {
	terminal(s, pane).filter(|term| term.screen().after_prompt())
}

/// Whether pane `pane`'s prompts may be told of: not in a muted tab, on a
/// quieted host or an agent's, which says itself when it waits.
fn may_tell(s: &Session, pane: u64) -> bool {
	!s.pane_tab(pane).is_some_and(|tab| s.inbox.muted(tab.id))
		&& !s.pane_host_quiet(pane)
		&& !s.pane(pane).is_some_and(Pane::is_agent)
}

/// Removes `ask`'s notification, if it is up.
fn take_back(app: &mut Tern, ask: &Ask) {
	if ask.prompt.as_ref().is_some_and(|prompt| prompt.shown) {
		app.system.remove_notification(&id(ask.pane));
	}
}

/// Has [`sync`] run by `due`, by one alarm; `None`: not at all. One set for
/// sooner stays: [`sync`] sets the next then, so output that keeps putting
/// `due` off sets none each time.
fn arm(app: &mut Tern, due: Option<Instant>) {
	let now = stencil_time::clock::instant();
	if let Some((_, at)) = app.passwords.alarm
		&& at > now
		&& due.is_some_and(|due| at <= due)
	{
		return;
	}
	match app.passwords.alarm.take() {
		Some((Alarm::Timer(owner, timer), _)) => app.ui.cancel_timer_for(owner, timer),
		Some((Alarm::Sleep(sleep), _)) => sleep.abort(),
		None => {},
	}
	let Some(due) = due else {
		return;
	};
	let left = due.saturating_duration_since(now) + Duration::from_millis(1);
	let alarm = if stencil_time::clock::is_virtual() {
		let owner = app.stage.root();
		let timer = app.ui.after_for(owner, left.as_secs_f64() * 1000.0, |doc| {
			defer_tracked(doc, |app| {
				app.passwords.alarm = None;
				sync(app);
			});
		});
		Alarm::Timer(owner, timer)
	} else {
		let wake = app.service_wake(Capability::Passwords);
		let sleep = stencil_os::io(stencil_thread::Qos::User).spawn(async move {
			tokio::time::sleep(left).await;
			wake.wake();
		});
		Alarm::Sleep(sleep.abort_handle())
	};
	app.passwords.alarm = Some((alarm, due));
}

/// The id of the notification about pane `pane`'s password prompt.
fn id(pane: u64) -> String {
	format!("{}{pane}", notices::PASSWORD_PREFIX)
}

#[cfg(test)]
mod tests {
	use std::sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	};

	use stencil_ui::InputEvent;
	use stencil_window::Doc as _;

	use super::*;
	use crate::{
		daemon::{
			client::{self, Client, Welcome},
			identity::Identity,
			wire::{self, Reply},
		},
		layout::Axis,
		session::{
			file::{FileRef, Open, Where},
			hosts::{HostId, LOCAL, host_of, native},
		},
		settings::{Settings, agents::AgentSettings},
		view::{ask, file, guard, palette, peek, prefs, report},
	};

	/// A program's far end that says whether it reads a password, and notes
	/// that it was asked.
	#[derive(Clone, Default)]
	struct Far {
		hidden: Arc<AtomicBool>,
		asked:  Arc<AtomicBool>,
	}

	impl stencil_term::Link for Far {
		fn write(&mut self, _: &[u8]) {}

		fn resize(&mut self, _: u16, _: u16, _: u16, _: u16) {}

		fn paste(&mut self, _: &str, _: Vec<(String, Vec<u8>)>) {}

		fn exit_status(&mut self) -> Option<i32> {
			None
		}

		fn clear(&mut self) {}

		fn password_input(&self) -> bool {
			self.asked.store(true, Ordering::Relaxed);
			self.hidden.load(Ordering::Relaxed)
		}
	}

	/// A pane's screen as a session has it: commands get their lenses.
	fn screen() -> stencil_term::Screen {
		let lenses = Arc::new(tern_lens::Registry::default());
		let config = crate::profile::config(stencil_term::Theme::default(), 1000, lenses);
		let mut screen = stencil_term::Screen::with_config(80, 24, config);
		screen.set_surface_env(stencil_term::SurfaceEnv {
			enabled: true,
			lenses: true,
			..stencil_term::SurfaceEnv::default()
		});
		screen
	}

	/// A window in the background, a command running in its pane.
	struct Away {
		app:    Tern,
		pane:   u64,
		far:    Far,
		feed:   stencil_term::Inbox,
		ms:     f64,
		/// Draws the tooltips, as in every window.
		chrome: stencil_kit::chrome::Chrome,
	}

	impl Away {
		/// On a clock the test moves ([`Self::wait`]).
		fn new(notify_password: bool) -> Self {
			stencil_time::clock::set_virtual(0.0);
			Self::open(notify_password)
		}

		fn open(notify_password: bool) -> Self {
			let agents = AgentSettings { notify_password, ..AgentSettings::default() };
			let settings = Settings { agents, ..Settings::default() };
			let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
			app.ui.set_viewport(1280.0, 800.0, 1.0);
			let pane = app.session.focus_id().expect("a pane");
			let (far, feed) = (Far::default(), stencil_term::Inbox::new());
			app.session.pane_mut(pane).expect("the pane").term =
				Some(Terminal::remote(screen(), far.clone(), &feed));
			let chrome = stencil_kit::chrome::Chrome::default();
			let mut away = Self { app, pane, far, feed, ms: 0.0, chrome };
			away.look(false);
			away.start("sudo%20install%20--key%20s3cret");
			assert!(away.runs(), "the scripted command runs");
			away
		}

		/// A turn of the window, which takes its terminals back from their
		/// views first. It draws while it is in front.
		fn turn(&mut self) {
			self.app.stage.reclaim_terms(&mut self.app.session);
			sync(&mut self.app);
			if self.app.session.window_focused {
				self.frame();
			}
		}

		fn frame(&mut self) {
			self.app.render();
			self.update();
		}

		/// An update as a window's driver has it: whether another frame is due.
		fn update(&mut self) -> bool {
			let more = stencil_window::update(&mut self.app, self.ms);
			let chrome: &mut dyn stencil_window::Extension<Tern> = &mut self.chrome;
			let changed = chrome.updated(self.app.ui());
			self.app.stage.reclaim_terms(&mut self.app.session);
			more || changed
		}

		/// The frames an overlay takes to come or go.
		fn frames(&mut self) {
			for _ in 0..10 {
				self.ms += 50.0;
				stencil_time::clock::set_virtual(self.ms);
				self.frame();
			}
		}

		/// The pointer rests at `(x, y)`.
		fn point(&mut self, x: f32, y: f32) {
			self.app.ui.handle_input(InputEvent::PointerMove {
				x,
				y,
				pointer: stencil_ui::Pointer::MOUSE,
				mods: stencil_ui::Modifiers::default(),
			});
			self.app.drain_deferred();
			// A tooltip comes after half a second, and is placed a frame later.
			self.frames();
			self.frames();
		}

		/// The pointer rests on the tab, whose card shows below it.
		fn hover_tab(&mut self) {
			let tab = self.app.ui.query_all("#tabbar .tt").expect("a selector")[0];
			let r = self.app.ui.rect(tab).raw();
			self.point(r.x + r.w / 2.0, r.y + r.h / 2.0);
		}

		/// The pointer rests on a control above the cell the program is at, whose
		/// tooltip shows over that, below the pointer's arrow.
		fn hover_tip(&mut self) {
			let (_, cell) = place(&self.app, self.pane).expect("its cell");
			let ui = &mut self.app.ui;
			let tip = ui.create(stencil_ui::Tag::Button);
			let (x, y) = (cell.x - 6.0, cell.y - 34.0);
			let at = format!("left: {x}px; top: {y}px; width: 20px; height: 12px");
			ui.set_style(tip, format!("position: fixed; z-index: 99; {at}").as_str());
			ui.set_attr(tip, "title", "A control with a long name of its own");
			let body = ui.body();
			ui.append(body, tip);
			self.frame();
			self.point(x + 10.0, y + 6.0);
		}

		/// The pointer leaves for the empty part of the pane, and the window
		/// draws the frames its document asks for, no others.
		fn leave(&mut self) {
			self.app.ui.handle_input(InputEvent::PointerMove {
				x:       640.0,
				y:       700.0,
				pointer: stencil_ui::Pointer::MOUSE,
				mods:    stencil_ui::Modifiers::default(),
			});
			let (end, mut more) = (self.ms + 2000.0, false);
			loop {
				let ui = &self.app.ui;
				if more || ui.needs_paint() {
					self.ms += 16.0;
				} else if let Some(due) = ui.next_timer_due().filter(|&due| due < end) {
					self.ms = due.max(self.ms + 1.0);
				} else {
					break;
				}
				stencil_time::clock::set_virtual(self.ms);
				more = self.update();
				if self.ms >= end {
					break;
				}
			}
		}

		/// Whether a passive layer is over the cell the program is at.
		fn layered(&self) -> bool {
			let (_, cell) = place(&self.app, self.pane).expect("its cell");
			self
				.app
				.ui
				.passive_layer_at(cell.x + cell.w / 2.0, cell.y + cell.h / 2.0)
		}

		/// The window gets or loses the focus.
		fn look(&mut self, on: bool) {
			focus(&mut self.app, on);
			if on {
				self.frame();
			}
		}

		/// A click in the Files pane shows a file over the tab's panes.
		fn glimpse(&mut self) {
			let file = FileRef { host: LOCAL, path: "/tmp/notes.md".into() };
			let open = Open::new(file, Where::Glimpse);
			self.app.session.open_file(&open).expect("opens");
		}

		/// The user scrolls the pane `lines` back (negative: towards the end),
		/// which the window draws without a turn of its own.
		fn scroll(&mut self, lines: i32) {
			let Tern { ui, session, stage, .. } = &mut self.app;
			stage.reclaim_terms(session);
			let term = session.pane_mut(self.pane).expect("the pane").term.as_mut();
			let term = term.expect("its terminal");
			let grid = stage.grid_handle(self.pane).expect("its grid");
			grid.with_grid(ui, |grid, ui| grid.scroll_by(ui, term, lines));
			stencil_window::update(&mut self.app, self.ms);
			self.app.stage.reclaim_terms(&mut self.app.session);
		}

		fn start(&mut self, line: &str) {
			self.print(&format!("\x1b]133;A\x07$ \x1b]133;C;cmdline_url={line}\x07"));
		}

		fn print(&mut self, output: &str) {
			self.feed.push(output.as_bytes());
			self.app.stage.reclaim_terms(&mut self.app.session);
			self.app.session.poll();
			self.turn();
		}

		/// Another command runs in the pane.
		fn run(&mut self, line: &str) {
			self.print("\x1b]133;D;0\x07");
			self.start(line);
		}

		/// `output` comes as it does to a window out of sight: by a wake, with
		/// no frame after it.
		fn deliver(&mut self, output: &str) {
			self.feed.push(output.as_bytes());
			self.app.resume_session();
		}

		/// Whether the window sees the scripted command run and read a password
		/// as the script has it.
		fn runs(&self) -> bool {
			self.app.session.pane(self.pane).is_some_and(|p| {
				p.commands.running.is_some()
					&& p.term.as_ref().is_some_and(|term| {
						term.password_input() == self.far.hidden.load(Ordering::Relaxed)
					})
			})
		}

		/// The program turns echo off (`on`) or back on.
		fn hide(&mut self, on: bool) {
			self.far.hidden.store(on, Ordering::Relaxed);
			self.turn();
		}

		/// A command's block catches up with its output, which the clock of a
		/// session under test, standing still, holds back.
		fn catch_up(&mut self) {
			self.app.stage.reclaim_terms(&mut self.app.session);
			let pane = self.app.session.pane_mut(self.pane).expect("the pane");
			let term = pane.term.as_mut().expect("its terminal");
			term.set_surface_clock(stencil_term::SurfaceClock::Fixed(1000));
			term.pump();
		}

		/// `secs` pass; what the timer does is done when it is due.
		fn wait(&mut self, secs: f64) {
			self.ms = secs.mul_add(1000.0, self.ms);
			stencil_time::clock::set_virtual(self.ms);
			self.turn();
		}

		/// What the notifications shown say: title and body.
		fn shown(&self) -> Vec<(String, String)> {
			let system = self.app.system.json();
			let text = |n: &serde_json::Value, key: &str| n[key].as_str().unwrap_or("").to_owned();
			system["notifications"]
				.as_array()
				.expect("a list")
				.iter()
				.map(|n| (text(n, "title"), text(n, "body")))
				.collect()
		}

		fn timed(&self) -> bool {
			self.app.passwords.alarm.is_some()
		}
	}

	/// How a pane's mirror gets in sync again after its link dropped.
	#[derive(Clone, Copy, Debug)]
	enum Resume {
		/// By the output it missed: none here, nor word of the prompt, which
		/// started before the last output it has.
		Replay,
		/// By a fresh screen.
		Screen,
		/// By a fresh screen from a new connection: the link was given up.
		Retry,
	}

	/// An [`Away`] whose command runs on another machine and stops at a
	/// password prompt.
	struct Linked {
		away:   Away,
		client: Client,
		/// The screen as the daemon there has it.
		screen: stencil_term::Screen,
	}

	impl Linked {
		fn new() -> Self {
			Self::running("sudo%20install")
		}

		fn running(line: &str) -> Self {
			let mut away = Away::new(true);
			let client = client::recording(wire::VERSION, None).0;
			away
				.app
				.session
				.attach_client("me@box", client.clone(), Self::welcome())
				.expect("a host");
			away.pane = away.app.session.focus_id().expect("a pane there");
			let mut linked = Self { away, client, screen: screen() };
			linked
				.screen
				.feed(format!("\x1b]133;A\x07$ \x1b]133;C;cmdline_url={line}\x07").as_bytes());
			linked.send_screen(false);
			linked.away.wait(10.0);
			let pane = native(linked.away.pane);
			linked.client.hear(Reply::PasswordInput { pane, on: true });
			let prompt = b"[sudo] password for me: ";
			linked.screen.feed(prompt);
			linked.client.hear(Reply::Output {
				pane,
				bytes: bytes::Bytes::from_static(prompt),
				seq: 2,
				credit: 0,
			});
			linked.away.app.resume_session();
			assert_eq!(linked.waits(), Some(true));
			linked
		}

		fn welcome() -> Welcome {
			Welcome {
				ids:      1 << 20,
				layout:   None,
				identity: Identity::local(),
				conn:     1,
				build:    None,
				version:  wire::VERSION,
				plugins:  None,
				window:   None,
			}
		}

		fn host(&self) -> HostId {
			host_of(self.away.pane)
		}

		fn waits(&mut self) -> Option<bool> {
			let app = &mut self.away.app;
			app.stage.reclaim_terms(&mut app.session);
			app.session.password_input(self.away.pane)
		}

		/// The daemon lists the pane and sends its screen, then whether it
		/// reads a password; the window looks after each.
		fn send_screen(&mut self, on: bool) {
			let pane = native(self.away.pane);
			for reply in [
				Reply::Panes { epoch: 7, panes: vec![pane] },
				Reply::Snapshot {
					pane,
					cols: self.screen.cols(),
					rows: self.screen.rows(),
					exited: None,
					keep_open: false,
					screen: self.screen.save().into(),
					instance: 1,
					restart_id: 0,
				},
				Reply::PasswordInput { pane, on },
				Self::synced(pane, false),
			] {
				self.client.hear(reply);
				self.away.app.resume_session();
			}
		}

		const fn synced(pane: u64, replayed: bool) -> Reply {
			Reply::Synced {
				pane,
				seq: 2,
				lines: 0,
				replayed,
				gone: false,
				generation: 0,
				child_pid: None,
			}
		}

		/// The link drops for a minute.
		fn drop_link(&mut self, resume: Resume) {
			match resume {
				Resume::Replay | Resume::Screen => self.client.drop_link(),
				Resume::Retry => self.client.lose_link(),
			}
			self.away.app.resume_session();
			self.away.wait(60.0);
			assert_eq!(self.waits(), None, "nobody can say");
			assert!(!self.away.timed(), "nothing to wait for but the link");
		}

		/// It is back, and the command there still asks (`on`) or not.
		fn restore_link(&mut self, resume: Resume, on: bool) {
			if matches!(resume, Resume::Retry) {
				self.client = client::recording(wire::VERSION, None).0;
				let host = self.host();
				self
					.away
					.app
					.session
					.attach_host(host, self.client.clone(), Self::welcome());
			} else {
				self.client.restore_link();
			}
			self.away.app.resume_session();
			if matches!(resume, Resume::Replay) {
				let pane = native(self.away.pane);
				self
					.client
					.hear(Reply::Panes { epoch: 7, panes: vec![pane] });
				if !on {
					self.client.hear(Reply::PasswordInput { pane, on });
				}
				self.client.hear(Self::synced(pane, true));
				self.away.app.resume_session();
			} else {
				self.send_screen(on);
			}
			assert_eq!(self.waits(), Some(on));
		}
	}

	/// Window `app` gets or loses the focus, in the order a window's driver
	/// has it: the app hears it, then its document, then what the app put off
	/// runs.
	fn focus(app: &mut Tern, on: bool) {
		app.window_focus(on);
		app.ui().handle_input(InputEvent::WindowFocus(on));
		app.refresh();
	}

	#[test]
	fn a_prompt_out_of_sight_is_told_of_once_the_user_leaves() {
		let mut away = Away::new(true);
		away.look(true);
		away.app.session.new_tab();
		away.app.render();
		away.wait(10.0);
		away.print("Password: ");
		away.hide(true);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "the user is in another tab");
		away.look(false);
		assert!(away.shown().is_empty(), "perhaps on the way to another of Tern's windows");
		assert!(away.timed(), "nothing else would wake the window");
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
	}

	#[test]
	fn a_prompt_is_told_of_once_the_user_leaves_another_window() {
		let mut away = Away::new(true);
		// Not by a driver: with one the output is parsed on another thread,
		// which this clock does not wait for.
		let woken = away.app.wakes.bus.listen(&[Capability::Passwords]);
		crate::view::windows::attach(&mut away.app, stencil_thread::Wake::default());
		let settings = away.app.session.settings.clone();
		let mut other = Tern::new(Session::new(settings, std::env::temp_dir(), true));
		crate::view::windows::attach(&mut other, stencil_thread::Wake::default());
		focus(&mut other, true);
		away.app.refresh();
		away.wait(10.0);
		away.print("Password: ");
		away.hide(true);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "the user is in the other window");
		woken.drain();
		focus(&mut other, false);
		assert!(woken.try_recv().is_ok(), "the window hears of it");
		away.app.refresh();
		assert!(away.shown().is_empty() && away.timed());
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
	}

	#[test]
	fn a_prompt_that_comes_with_its_output_is_told_of_without_any_frames() {
		let mut away = Away::open(true);
		away.app.ui.set_occluded(true);
		let pane = away.app.session.pane_mut(away.pane).expect("the pane");
		pane.commands.running.as_mut().expect("a command").started =
			Instant::now().checked_sub(RAN).expect("the machine was up");
		let woken = away.app.wakes.bus.listen(&[Capability::Passwords]);
		woken.drain();
		away.far.hidden.store(true, Ordering::Relaxed);
		away.deliver("[sudo] password for me: ");
		assert!(away.shown().is_empty(), "it has yet to rest");
		woken
			.recv_timeout(Duration::from_secs(10))
			.expect("a wake once it rested");
		away.app.refresh();
		assert_eq!(away.shown().len(), 1);
	}

	#[test]
	fn a_prompt_is_told_of_in_time_while_another_pane_prints() {
		let mut away = Away::new(true);
		away.app.ui.set_occluded(true);
		away.app.session.split(crate::layout::Axis::Row);
		let other = away.app.session.focus_id().expect("a pane");
		let (screen, noise) = (stencil_term::Screen::new(80, 24), stencil_term::Inbox::new());
		away.app.session.pane_mut(other).expect("the pane").term =
			Some(Terminal::remote(screen, Far::default(), &noise));
		away.deliver("");
		away.ms = 10_000.0;
		stencil_time::clock::set_virtual(away.ms);
		away.far.hidden.store(true, Ordering::Relaxed);
		noise.push(b"line\r\n");
		away.deliver("Password: ");
		for tenth in 1..=20 {
			assert!(away.shown().is_empty(), "after {tenth} tenths of a second");
			away.ms += 100.0;
			stencil_time::clock::set_virtual(away.ms);
			noise.push(b"line\r\n");
			away.deliver("");
		}
		assert_eq!(away.shown().len(), 1, "two seconds after it came");
	}

	/// A minimized or covered window draws no frames, which run a document's
	/// timers: only wakes reach it.
	#[test]
	fn a_prompt_is_told_of_without_any_frames() {
		let mut away = Away::open(true);
		away.print("Password: ");
		away.hide(true);
		// Of the wait half a second is left.
		let now = Instant::now();
		let ago = |ms| {
			now.checked_sub(Duration::from_millis(ms))
				.expect("the machine was up")
		};
		away.app.passwords.away = Some(ago(1_500));
		let ask = &mut away.app.passwords.asks[0];
		ask.started = ago(5_000);
		ask.prompt.as_mut().expect("a prompt").since = ago(1_500);
		// Any other wake would have the window look too, but none is due.
		let woken = away.app.wakes.bus.listen(&[Capability::Passwords]);
		woken.drain();
		away.turn();
		assert!(away.shown().is_empty());
		woken
			.recv_timeout(Duration::from_secs(10))
			.expect("a wake once it is due");
		away.app.refresh();
		assert_eq!(away.shown().len(), 1);
	}

	#[test]
	fn a_prompt_posts_once_after_two_seconds_and_goes_once_answered() {
		let mut away = Away::new(true);
		away.wait(10.0);
		away.print("[sudo] password for me: ");
		away.hide(true);
		assert!(away.timed(), "one timer runs until it is due");
		away.wait(1.9);
		assert!(away.shown().is_empty(), "1.9 s");
		away.wait(0.1);
		let told = [(String::from("install"), String::from("Waiting for a password"))];
		assert_eq!(away.shown(), told, "neither the prompt nor the arguments");
		assert!(!away.timed(), "nothing is left to wait for");
		away.wait(60.0);
		away.hide(false);
		assert!(away.shown().is_empty(), "answered");
		// Asked again before anyone looked (a wrong password).
		away.print("\r\nSorry, try again.\r\n[sudo] password for me: ");
		away.hide(true);
		away.wait(10.0);
		assert_eq!(away.shown(), told, "each prompt counts by itself");
		away.look(true);
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty(), "this prompt was seen");
		away.hide(false);
		away.print("\r\nPassword: ");
		away.hide(true);
		away.wait(2.0);
		assert_eq!(away.shown(), told, "a new prompt after a look is news");
		away.print("\x1b]133;D;0\x07");
		assert!(away.shown().is_empty(), "its command ended");
	}

	/// What a program that never turns echo back on prints from one prompt to
	/// the next.
	const NEXT_PROMPTS: [&str; 4] = [
		"\r\nAdmin password: ",
		"\r\nSorry, try again.\r\nDB password: ",
		"\r\x1b[KAdmin password: ",
		"\x1b[2J\x1b[HDB password: ",
	];

	#[test]
	fn a_look_at_one_prompt_is_none_at_the_next_while_typing_stays_hidden() {
		for next in NEXT_PROMPTS {
			let mut away = Away::new(true);
			away.look(true);
			away.print("DB password: ");
			away.hide(true);
			away.look(false);
			away.wait(60.0);
			assert!(away.shown().is_empty() && !away.timed(), "the user saw this one");
			away.print(next);
			away.wait(1.9);
			assert!(away.shown().is_empty(), "{next:?} has yet to rest");
			away.wait(0.1);
			assert_eq!(away.shown().len(), 1, "nobody saw {next:?}");
		}
	}

	#[test]
	fn a_notice_goes_once_its_prompt_is_answered_while_typing_stays_hidden() {
		for next in NEXT_PROMPTS.into_iter().chain(["\r\nMigrating", "\r\n"]) {
			let mut away = Away::new(true);
			away.wait(10.0);
			away.print("DB password: ");
			away.hide(true);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1);
			away.print(next);
			assert!(away.shown().is_empty(), "answered on another device: {next:?}");
		}
	}

	#[test]
	fn a_prompt_seen_before_a_resize_stays_silent_after() {
		let mut away = Away::new(true);
		away.look(true);
		away.print("Unpacking a package with a long name\r\nDB password: ");
		away.hide(true);
		away.look(false);
		for (cols, rows) in [(9, 6), (120, 40)] {
			away.app.stage.reclaim_terms(&mut away.app.session);
			let pane = away.app.session.pane_mut(away.pane).expect("the pane");
			pane.term.as_mut().expect("its terminal").resize(cols, rows);
			away.wait(10.0);
			away.wait(10.0);
			assert!(away.shown().is_empty() && !away.timed(), "{cols}x{rows}: the same prompt");
		}
	}

	#[test]
	fn what_is_no_password_wait_says_nothing() {
		for (what, output, hidden) in [
			("typing is shown", "Name: ", false),
			("no prompt", "Installing", true),
			("keys hidden while it works", "Downloading: 40%", true),
			("a cursor elsewhere", "Password:\x1b[10;1H", true),
			("a form's far field", "Password:          ", true),
			("a full-screen program", "\x1b[?1049hPassword: ", true),
			("a hidden cursor", "\x1b[?25lWorking: ", true),
			("a question", "Continue? ", true),
		] {
			let mut away = Away::new(true);
			away.wait(10.0);
			away.print(output);
			away.hide(hidden);
			away.wait(5.0);
			away.wait(30.0);
			assert!(away.runs() && away.shown().is_empty(), "{what}");
			assert!(!away.timed(), "{what}: no timer goes on");
		}
		// Output starts the wait over.
		let mut away = Away::new(true);
		away.wait(10.0);
		away.hide(true);
		for _ in 0..20 {
			away.print("Copying: ");
			away.wait(1.0);
		}
		assert!(away.runs() && away.shown().is_empty(), "it still prints");
		// Answered at once.
		let mut away = Away::new(true);
		away.wait(10.0);
		away.print("Password: ");
		away.hide(true);
		away.wait(1.0);
		away.hide(false);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "answered at once");
	}

	#[test]
	fn a_prompt_is_told_only_when_nobody_is_there_and_wants_to_know() {
		let asks = |away: &mut Away| {
			away.print("Password: ");
			away.hide(true);
			away.wait(1.0);
		};
		let mut away = Away::new(true);
		asks(&mut away);
		away.wait(2.0);
		assert!(away.shown().is_empty(), "its command ran for three seconds");
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1, "and now for five");

		let mut away = Away::new(true);
		away.wait(10.0);
		away.look(true);
		asks(&mut away);
		away.wait(9.0);
		away.look(false);
		away.wait(9.0);
		assert!(away.shown().is_empty(), "the user saw it and left");

		let mut away = Away::new(true);
		away.wait(10.0);
		let tab = away.app.session.pane_tab(away.pane).expect("its tab").id;
		away.app.session.mute_tab(tab, true);
		asks(&mut away);
		away.wait(9.0);
		assert!(away.shown().is_empty() && !away.timed(), "a muted tab");

		let mut away = Away::new(true);
		away.print("\x1b]133;D;0\x07");
		away.wait(10.0);
		asks(&mut away);
		away.wait(9.0);
		assert!(away.shown().is_empty(), "no command runs");
	}

	#[test]
	fn a_notice_goes_once_its_tab_is_muted_and_comes_back_once_it_is_not() {
		let mut away = Away::new(true);
		away.wait(10.0);
		away.print("Password: ");
		away.hide(true);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
		let tab = away.app.session.pane_tab(away.pane).expect("its tab").id;
		away.app.session.new_tab();
		away.look(true);
		assert_eq!(away.shown().len(), 1, "the user is in another tab");
		away.app.session.mute_tab(tab, true);
		away.frame();
		assert!(away.shown().is_empty(), "muted with Tern in front");
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "still muted");
		away.app.session.mute_tab(tab, false);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1, "it still waits, and nobody saw it");
		away.app.session.mute_tab(tab, true);
		away.wait(0.0);
		assert!(away.shown().is_empty(), "muted with Tern in the background");
	}

	#[test]
	fn a_notice_goes_once_its_host_is_quieted_also_while_its_link_is_down() {
		for down in [false, true] {
			let mut linked = Linked::new();
			linked.away.wait(2.0);
			assert_eq!(linked.away.shown().len(), 1);
			if down {
				linked.drop_link(Resume::Screen);
			}
			let here = linked.away.app.session.panes[0].id;
			assert_ne!(here, linked.away.pane);
			linked.away.app.session.focus(here);
			linked.away.look(true);
			assert_eq!(linked.away.shown().len(), 1, "the user is in another tab");
			linked.away.app.session.set_host_quiet("me@box", true);
			linked.away.frame();
			assert!(linked.away.shown().is_empty(), "link down: {down}");
			linked.away.look(false);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty() && !linked.away.timed(), "link down: {down}");
		}
	}

	#[test]
	fn a_look_before_the_prompt_is_none_at_it() {
		let mut away = Away::new(true);
		away.print("Installing");
		away.hide(true);
		away.wait(10.0);
		away.look(true);
		away.print(".");
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty(), "no prompt yet");
		away.print("\r\nPassword: ");
		away.wait(1.9);
		assert!(away.shown().is_empty(), "it has yet to rest");
		away.wait(0.1);
		assert_eq!(away.shown().len(), 1);
		away.wait(60.0);
		assert_eq!(away.shown().len(), 1, "once");
		away.look(true);
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "now the user saw it");
	}

	#[test]
	fn a_look_at_older_output_is_none_at_the_prompt_below_it() {
		for came_while_away in [true, false] {
			let mut away = Away::new(true);
			away.look(true);
			away.print(&"Unpacking\r\n".repeat(200));
			away.wait(10.0);
			away.scroll(100);
			if came_while_away {
				away.look(false);
			}
			away.print("[sudo] password for me: ");
			away.hide(true);
			away.wait(2.0);
			assert_eq!(away.shown().len(), usize::from(came_while_away));
			away.look(true);
			away.wait(5.0);
			away.look(false);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1, "nobody saw it (came while away: {came_while_away})");
		}
	}

	#[test]
	fn scrolling_down_to_the_prompt_is_a_look_at_it() {
		let mut away = Away::new(true);
		away.look(true);
		away.print(&"Unpacking\r\n".repeat(200));
		away.wait(10.0);
		away.scroll(100);
		away.look(false);
		away.print("[sudo] password for me: ");
		away.hide(true);
		away.wait(2.0);
		away.look(true);
		assert_eq!(away.shown().len(), 1, "it is still below what shows");
		away.scroll(-1000);
		assert!(away.shown().is_empty(), "now it is in sight");
		// Back to what they read, then off.
		away.scroll(100);
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "the user saw it and left");
	}

	#[test]
	fn a_prompt_under_a_glimpse_is_told_of_once_the_user_leaves() {
		let mut away = Away::new(true);
		away.app.session.split(Axis::Row);
		away.look(true);
		away.print(&"\r\n".repeat(12));
		away.glimpse();
		away.frames();
		away.print("[sudo] password for me: ");
		away.hide(true);
		away.wait(10.0);
		away.look(false);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1, "the user read the file over it");
	}

	/// Has the pointer rest where it brings up a passive layer.
	type Hover = fn(&mut Away);

	/// What shows over the prompt and lets the pointer through: the card of
	/// the tab, and a tooltip. Gone once the pointer is elsewhere.
	const PASSIVE: [(&str, Hover); 2] =
		[("a tab card", Away::hover_tab), ("a tooltip", Away::hover_tip)];

	#[test]
	fn a_prompt_under_a_passive_layer_is_told_of_once_the_user_leaves() {
		for (what, hover) in PASSIVE {
			let mut away = Away::new(true);
			away.look(true);
			hover(&mut away);
			away.print("Password: ");
			away.hide(true);
			away.wait(10.0);
			assert!(away.layered(), "{what} is over the prompt");
			away.look(false);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1, "{what} hid it");
		}
	}

	#[test]
	fn a_notice_stays_while_a_passive_layer_is_over_its_prompt() {
		let block = [("a tooltip", Away::hover_tip as Hover)];
		let covers = PASSIVE.map(|cover| (cover, false));
		for ((what, hover), lensed) in covers.into_iter().chain(block.map(|cover| (cover, true))) {
			let mut away = Away::new(true);
			away.look(true);
			away.glimpse();
			away.frames();
			away.look(false);
			if lensed {
				away.run("make%20install");
			}
			away.wait(10.0);
			away.print("Password: ");
			away.hide(true);
			away.wait(2.0);
			let screen = terminal(&away.app.session, away.pane)
				.expect("its terminal")
				.screen();
			assert_eq!(screen.capturing().is_some(), lensed);
			assert_eq!(away.shown().len(), 1, "{what}: told of");
			away.look(true);
			away.frames();
			hover(&mut away);
			let glimpse = away.app.session.glimpse().expect("a glimpse").pane;
			away.app.session.close_pane(glimpse);
			away.frames();
			assert!(away.layered(), "{what} is over the prompt");
			assert_eq!(away.shown().len(), 1, "{what} hides it still");
			away.leave();
			assert!(!away.layered(), "{what} went");
			assert!(away.shown().is_empty(), "without {what} it is in sight");
		}
	}

	/// Mounts something over the cell the program is at.
	type Cover = fn(&mut Away) -> NodeId;

	/// What is drawn over the window and lets the pointer through without being
	/// a layer.
	const UNLAYERED: [(&str, Cover); 2] = [
		("the signature help of an editor beside it", |away| {
			let (_, cell) = place(&away.app, away.pane).expect("its cell");
			let caret = Rect::new(cell.x - 100.0, cell.y + 35.0, 1.0, cell.h);
			let label = "fn install(package: &str, into: &Path, force: bool) -> Result<()>";
			file::lsp::signature_at(&mut away.app.ui, caret, label)
		}),
		("the notice as profiling starts", |away| {
			let body = away.app.ui.body();
			report::notice(&mut away.app.ui, body)
		}),
	];

	#[test]
	fn a_prompt_under_what_lets_the_pointer_through_is_not_seen() {
		for (what, cover) in UNLAYERED {
			let mut away = Away::new(true);
			away.look(true);
			away.wait(10.0);
			away.print("\x1b[H");
			// In the middle of the window, where the notice is.
			let (_, first) = place(&away.app, away.pane).expect("its cell");
			let row = ((400.0 - first.y) / first.h).round();
			let col = ((640.0 - first.x) / first.w).round() - 10.0;
			away.print(&format!("\x1b[{row};{col}H"));
			let cover = cover(&mut away);
			away.frames();
			away.print("Password: ");
			away.hide(true);
			away.look(false);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1, "{what} hid it");
			away.look(true);
			away.frames();
			assert_eq!(away.shown().len(), 1, "{what} hides it still");
			away.app.ui.remove(cover);
			away.frames();
			assert!(away.shown().is_empty(), "without {what} it is in sight");
		}
	}

	#[test]
	fn a_prompt_under_the_chip_of_a_copy_is_not_seen_until_it_goes() {
		let mut away = Away::new(true);
		away.look(true);
		away.wait(10.0);
		away.look(false);
		away.print("Password: ");
		away.hide(true);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
		let (grid, cell) = place(&away.app, away.pane).expect("its cell");
		let ui = &mut away.app.ui;
		let chip = ui.query_all_in(grid, ".tv-copied").expect("a selector")[0];
		let origin = ui.rect(ui.parent(chip).expect("the cells")).raw();
		let (x, y) = (cell.x - origin.x - 10.0, cell.y - origin.y - 3.0);
		let shown = format!("display: inline-flex; left: {x}px; top: {y}px; animation: none");
		ui.set_style(chip, shown.as_str());
		away.frame();
		away.look(true);
		away.frames();
		assert_eq!(away.shown().len(), 1, "the chip hides it");
		away.app.ui.set_style(chip, "");
		away.frames();
		assert!(away.shown().is_empty(), "now it is in sight");
	}

	#[test]
	fn a_prompt_under_no_more_than_a_clear_box_or_the_dim_of_its_pane_is_seen() {
		let mut away = Away::new(true);
		away.app.session.split(Axis::Row);
		away.look(true);
		let ui = &mut away.app.ui;
		let body = ui.body();
		let clear = ui.create(stencil_ui::Tag::Div);
		ui.set_style(clear, "position: fixed; z-index: 95; inset: 0; pointer-events: none");
		ui.append(body, clear);
		away.frames();
		away.wait(10.0);
		let dimmed = away.app.ui.query_all(".tn-pane.dim .tn-veil");
		assert_eq!(dimmed.expect("a selector").len(), 1, "the other pane has the focus");
		away.print("Password: ");
		away.hide(true);
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty() && !away.timed(), "the user saw it and left");
	}

	#[test]
	fn a_prompt_in_a_passive_picture_in_picture_is_in_sight() {
		let mut away = Away::new(true);
		away.app.session.split(Axis::Row);
		let below = away.app.session.focus_id().expect("the new pane");
		assert_ne!(below, away.pane);
		assert!(away.app.session.float(away.pane, Some(below), None));
		away.app.session.focus(below);
		away.look(true);
		away.frames();
		away.wait(10.0);
		away.look(false);
		away.print("Password: ");
		away.hide(true);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
		away.look(true);
		away.frames();
		let glance = away
			.app
			.ui
			.query_all(".tn-pane.pip.pip-glance")
			.expect("a selector");
		assert_eq!(glance.len(), 1, "it takes no presses");
		assert!(away.shown().is_empty(), "the card shows it");
		away.look(false);
		away.wait(10.0);
		assert!(away.shown().is_empty(), "the user saw it and left");
	}

	#[test]
	fn a_prompt_is_seen_once_what_covers_it_closes() {
		type Act = fn(&mut Away);
		let covers: [(&str, Act, Act); 6] = [
			("a glimpse", Away::glimpse, |a| {
				let glimpse = a.app.session.glimpse().expect("a glimpse").pane;
				a.app.session.close_pane(glimpse);
			}),
			("the settings", |a| prefs::open(&mut a.app, None), |a| prefs::close(&mut a.app)),
			("the palette", |a| palette::open(&mut a.app), |a| palette::close(&mut a.app)),
			(
				"a dialog",
				|a| {
					let pane = guard::Target::Pane(a.pane);
					ask::close(&mut a.app, vec![pane], &["make".into()]);
				},
				|a| {
					a.app.ui.handle_input(InputEvent::KeyDown {
						key:      stencil_ui::Key::Escape,
						mods:     stencil_ui::Modifiers::default(),
						repeat:   false,
						physical: Default::default(),
					});
					a.app.drain_deferred();
				},
			),
			(
				"the peek",
				|a| peek::show(&mut a.app, peek::Level::Peek),
				|a| peek::show(&mut a.app, peek::Level::Closed),
			),
			(
				"the overview",
				|a| peek::show(&mut a.app, peek::Level::Mission),
				|a| peek::show(&mut a.app, peek::Level::Closed),
			),
		];
		for (what, open, close) in covers {
			let mut away = Away::new(true);
			away.app.session.split(Axis::Row);
			away.look(true);
			open(&mut away);
			away.frames();
			away.wait(10.0);
			away.look(false);
			away.print("[sudo] password for me: ");
			away.hide(true);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1, "{what}: told of");
			away.look(true);
			away.wait(5.0);
			assert_eq!(away.shown().len(), 1, "{what} is over it still");
			close(&mut away);
			away.frames();
			assert!(away.shown().is_empty(), "{what} closed: it is in sight");
			away.look(false);
			away.wait(10.0);
			assert!(away.shown().is_empty(), "{what}: the user saw it and left");
		}
	}

	/// Commands whose output a lens takes into a block, what they print up to
	/// a prompt and whether the block shows the prompt.
	const LENSED: [(&str, &str, bool); 6] = [
		("make%20install", "Password: ", true),
		("make%20install", "cc -c main.c\r\n[sudo] password for me: ", true),
		("brew%20install%20jq", "==> Installing jq\r\nPassword:", true),
		("git%20push", "remote: Hello\r\nPassword for 'https://me@example.com': ", true),
		("cargo%20run", "     Running `target/debug/app`\r\nPassword: ", true),
		("npm%20install", "added 3 packages in 2s\r\nPassword: ", false),
	];

	#[test]
	fn a_prompt_in_a_commands_block_is_told_of_until_the_block_shows_it() {
		for (line, output, drawn) in LENSED {
			let mut away = Away::new(true);
			away.run(line);
			away.wait(10.0);
			away.print(output);
			let term = terminal(&away.app.session, away.pane).expect("its terminal");
			assert!(term.screen().capturing().is_some(), "{output:?}: a lens reads {line}");
			away.hide(true);
			away.wait(1.9);
			assert!(away.shown().is_empty(), "{output:?} has yet to rest");
			away.wait(0.1);
			assert_eq!(away.shown().len(), 1, "{output:?}");
			away.look(true);
			away.frames();
			assert_eq!(away.shown().is_empty(), drawn, "{output:?}: a look at it");
			away.look(false);
			away.wait(10.0);
			assert_eq!(away.shown().is_empty(), drawn, "{output:?}: the user left");
			away.print("\r\nToken: ");
			assert!(away.shown().is_empty(), "{output:?} was answered");
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1, "{output:?}: nobody saw the next one");
			away.hide(false);
			assert!(away.shown().is_empty(), "{output:?}: answered");
		}
	}

	#[test]
	fn a_look_at_older_output_of_a_commands_block_is_none_at_its_prompt() {
		// Drawn as it came, as the lens lists it and in a list that mounts only
		// the rows in sight.
		for (first, lines) in [("", 150), ("cc -c main.c\r\n", 150), ("cc -c main.c\r\n", 250)] {
			let mut away = Away::new(true);
			away.run("make%20install");
			away.look(true);
			away.print(&format!("{first}{}", "Unpacking\r\n".repeat(lines)));
			away.wait(10.0);
			away.frames();
			away.scroll(60);
			away.look(false);
			away.print("[sudo] password for me: ");
			away.hide(true);
			away.wait(2.0);
			assert_eq!(away.shown().len(), 1);
			away.catch_up();
			away.look(true);
			away.frames();
			assert_eq!(away.shown().len(), 1, "{first:?} {lines}: it is still below what shows");
			away.scroll(-1000);
			away.frames();
			assert!(away.shown().is_empty(), "{first:?} {lines}: now it is in sight");
		}
	}

	#[test]
	fn a_prompt_in_a_commands_block_is_the_same_once_its_link_is_back() {
		for resume in [Resume::Replay, Resume::Screen, Resume::Retry] {
			let mut linked = Linked::running("make%20install");
			linked.away.wait(2.0);
			assert_eq!(linked.away.shown().len(), 1, "{resume:?}");
			linked.drop_link(resume);
			linked.restore_link(resume, true);
			assert_eq!(linked.away.shown().len(), 1, "{resume:?}: it still waits");
			linked.away.look(true);
			linked.away.frames();
			assert!(linked.away.shown().is_empty(), "{resume:?}: the user saw it");
			linked.away.look(false);
			linked.drop_link(resume);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "{resume:?}: the same prompt");
		}
	}

	#[test]
	fn a_prompt_is_told_of_whatever_command_line_asks() {
		for (params, title) in [
			("cmdline_url=ssh%20router", "ssh"),
			("cmdline_url=docker%20run%20-it%20img", "docker"),
			("cmdline_url=cargo%20test%20-p%20codex", "cargo"),
			("cmdline_url=cd%20app%0Asudo%20make%20install", "Command"),
			// As bash and zsh send that one.
			(r"cmdline=$'cd app\nsudo make install'", "Command"),
			(r"cmdline=cd\ app$'\n'sudo\ make\ install", "Command"),
		] {
			let mut away = Away::new(true);
			away.print(&format!("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;C;{params}\x07"));
			away.wait(10.0);
			away.print("Password: ");
			away.hide(true);
			away.wait(2.0);
			let told = [(String::from(title), String::from("Waiting for a password"))];
			assert_eq!(away.shown(), told, "{params}");
		}
	}

	#[test]
	fn a_prompt_seen_before_its_link_dropped_stays_silent_after() {
		for resume in [Resume::Replay, Resume::Screen, Resume::Retry] {
			let mut linked = Linked::new();
			linked.away.look(true);
			linked.away.look(false);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "the user saw it and left");
			linked.drop_link(resume);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "{resume:?}: the same prompt");
		}
	}

	#[test]
	fn a_prompt_told_of_stays_told_through_a_lost_link_until_it_is_answered() {
		for resume in [Resume::Replay, Resume::Screen, Resume::Retry] {
			let mut linked = Linked::new();
			linked.away.wait(2.0);
			assert_eq!(linked.away.shown().len(), 1);
			linked.drop_link(resume);
			assert_eq!(linked.away.shown().len(), 1, "{resume:?}: a lost link answers nothing");
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			assert_eq!(linked.away.shown().len(), 1, "{resume:?}: it still waits");
			linked.drop_link(resume);
			linked.restore_link(resume, false);
			assert!(linked.away.shown().is_empty(), "{resume:?}: answered meanwhile");
		}
	}

	#[test]
	fn a_look_at_a_pane_whose_link_was_given_up_is_none_at_its_prompt() {
		for click in [false, true] {
			let mut linked = Linked::new();
			linked.away.wait(2.0);
			let told = [(String::from("install"), String::from("Waiting for a password"))];
			assert_eq!(linked.away.shown(), told);
			linked.drop_link(Resume::Retry);
			if click {
				// The system takes a clicked one away itself.
				let (app, id) = (&mut linked.away.app, id(linked.away.pane));
				app.system.remove_notification(&id);
				assert!(notices::clicked(app, &id, None));
			}
			linked.away.look(true);
			assert_eq!(linked.away.shown().is_empty(), click, "the pane shows no prompt");
			linked.away.look(false);
			linked.restore_link(Resume::Retry, true);
			linked.away.wait(1.9);
			assert_eq!(linked.away.shown().is_empty(), click, "it has yet to rest");
			linked.away.wait(0.1);
			assert_eq!(linked.away.shown(), told, "nobody saw it yet");
			linked.away.look(true);
			assert!(linked.away.shown().is_empty(), "now the prompt is in sight");
			linked.away.look(false);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "the user saw it and left");
		}
	}

	#[test]
	fn a_prompt_told_of_is_told_of_again_when_its_link_is_back_at_another_size() {
		for resume in [Resume::Screen, Resume::Retry] {
			let mut linked = Linked::new();
			linked.away.wait(2.0);
			assert_eq!(linked.away.shown().len(), 1);
			linked.drop_link(resume);
			linked.screen.resize(10, 24);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			assert_eq!(linked.away.shown().len(), 1, "{resume:?}: it waits unseen");
		}
	}

	#[test]
	fn a_prompt_seen_while_its_link_is_down_stays_silent_after() {
		for resume in [Resume::Replay, Resume::Screen] {
			let mut linked = Linked::new();
			linked.away.wait(2.0);
			assert_eq!(linked.away.shown().len(), 1);
			linked.drop_link(resume);
			linked.away.look(true);
			assert!(linked.away.shown().is_empty(), "{resume:?}: its screen is still there");
			linked.away.look(false);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "{resume:?}: the same prompt");
		}
	}

	#[test]
	fn a_seen_prompt_stays_silent_after_a_resize_and_a_lost_link() {
		for resume in [Resume::Screen, Resume::Retry] {
			let mut linked = Linked::new();
			linked.away.look(true);
			linked.away.look(false);
			for (cols, rows) in [(9, 3), (80, 24)] {
				linked.screen.resize(cols, rows);
				let app = &mut linked.away.app;
				app.stage.reclaim_terms(&mut app.session);
				let pane = app.session.pane_mut(linked.away.pane).expect("the pane");
				pane.term.as_mut().expect("its terminal").resize(cols, rows);
				linked.away.wait(1.0);
			}
			linked.drop_link(resume);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			assert!(linked.away.shown().is_empty(), "{resume:?}: the same prompt");
		}
	}

	#[test]
	fn a_prompt_that_came_while_the_link_was_down_is_news() {
		for resume in [Resume::Screen, Resume::Retry] {
			for next in ["\r\nToken: ", "\r\nSorry, try again.\r\n[sudo] password for me: "] {
				let mut linked = Linked::new();
				linked.away.look(true);
				linked.away.look(false);
				linked.drop_link(resume);
				linked.screen.feed(next.as_bytes());
				linked.restore_link(resume, true);
				linked.away.wait(10.0);
				linked.away.wait(10.0);
				assert_eq!(linked.away.shown().len(), 1, "{resume:?}: nobody saw {next:?}");
			}
		}
	}

	#[test]
	fn another_command_that_asks_once_the_link_is_back_is_news() {
		for resume in [Resume::Screen, Resume::Retry] {
			let mut linked = Linked::new();
			linked.away.look(true);
			linked.away.look(false);
			linked.drop_link(resume);
			linked.screen.feed(
				b"\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;C;cmdline_url=ssh%20far\x07Password: ",
			);
			linked.restore_link(resume, true);
			linked.away.wait(10.0);
			linked.away.wait(10.0);
			let told = [(String::from("ssh"), String::from("Waiting for a password"))];
			assert_eq!(linked.away.shown(), told, "{resume:?}");
		}
	}

	#[test]
	fn switched_off_it_looks_at_nothing_and_takes_back_what_it_said() {
		let mut away = Away::new(false);
		away.wait(10.0);
		away.print("Password: ");
		// What the lock cursor asks is not the point here.
		away.far.asked.store(false, Ordering::Relaxed);
		away.hide(true);
		away.wait(10.0);
		assert!(!away.far.asked.load(Ordering::Relaxed), "no pane is asked");
		assert!(away.shown().is_empty() && !away.timed());
		away.app.session.settings.agents.notify_password = true;
		away.wait(0.0);
		away.wait(2.0);
		assert_eq!(away.shown().len(), 1);
		away.app.session.settings.agents.notify_password = false;
		away.wait(0.0);
		assert!(away.shown().is_empty());
	}

	#[test]
	fn a_click_on_it_opens_its_pane() {
		let mut away = Away::new(true);
		assert!(notices::clicked(&mut away.app, &id(away.pane), None));
		assert!(notices::take_raise(&mut away.app));
	}
}
