//! **Session changes**: opens omp's own view of what its session changed,
//! from the tab bar, the palette and the phone's ⋯ sheet.
//!
//! omp says it has the view with `changes: true` on its composer's container
//! and opens it on a `changes.open` action there. An older omp, another agent
//! and a shell say nothing, so nothing is offered over them. The action goes
//! past the draft: nothing is typed or sent as a prompt.
//!
//! While something covers that chat (the view itself, omp's `/git`), the tab
//! bar's button keeps its place, disabled: the tools beside it don't move
//! under a pointer that just pressed it.

use serde_json::{Value, json};
use stencil_term::{Surface, SurfaceState, surface::part};
use stencil_ui::{Document, Event, NodeId, ui};

use super::{
	Tern,
	commands::Command,
	keymap,
	reactive::{self, Change, Phase, Reaction},
	stage,
	touch::{self, Haptic},
	workplane::ring::discover::first,
};

/// Shows the tab bar's button while the focused pane's chat offers the view,
/// enabled while the chat can hear it.
struct Offer;

impl Reaction for Offer {
	type Props = ();

	const PHASE: Phase = Phase::Details;
	const SCREENS: bool = true;

	fn react(app: &mut Tern, _: NodeId, (): &(), _: Change) {
		let offered = offered(app);
		let enabled = offered && available(app);
		let bar = super::tabbar::bar(app);
		let strip = super::tabbar::strip(app);
		let shows = (offered, enabled, stencil_i18n::revision(), keymap::revision());
		app.ui.memo::<Self, _>(bar, shows, |doc, bar| {
			doc.toggle_class(strip, "changes-offered", offered);
			let title = Command::SessionChanges.title();
			let label = Command::SessionChanges.label();
			for button in doc
				.query_all_in(bar, ".tn-changes-t")
				.expect("Session changes button selector")
			{
				doc.toggle_class(button, "offered", offered);
				ui!(patch doc, button =>
					<button title={&*title} aria-label={&*label} disabled={!enabled}/>
				);
			}
		});
	}
}

pub(in crate::view) fn install(app: &mut Tern) {
	let stage = app.stage.root();
	reactive::install::<Offer>(&mut app.ui, stage, ());
}

/// A click opens the view; the second of a double click is not another one.
pub(super) fn clicked(doc: &mut Document, ev: &Event) {
	if doc.attr(ev.current, "disabled").is_none() && ev.clicks < 2 {
		super::defer(doc, |app| Command::SessionChanges.run(app));
	}
}

/// The composer of chat `surface` that offers the view.
fn composer(surface: &Surface) -> Option<&str> {
	let doc = surface.doc();
	first(doc, doc.get("dock")?, |n| {
		part::composer(n) == Some("composer") && n.prop("changes") == Some(&Value::Bool(true))
	})
	.map(|n| n.id())
}

/// Whether the focused pane's chat offers the view, be it covered, asleep or
/// its link lost.
fn offered(app: &Tern) -> bool {
	let pane = app.session.focus_id().and_then(|id| app.session.pane(id));
	pane.and_then(|p| p.term.as_ref()).is_some_and(|term| {
		let surfaces = term.screen().surfaces();
		[surfaces.live(), surfaces.active_inline()]
			.into_iter()
			.flatten()
			.any(|s| composer(s).is_some())
	})
}

/// Where the focused chat hears that its view should open: the pane, the
/// chat's surface and the composer's node. `None` where omp offers no view
/// or could not hear it now (something covers the chat, it handed the pane to
/// another program, its link is lost), or while input typed as it slept,
/// started or had lost its link still waits for its composer: the view would
/// take the keys first.
fn target(app: &Tern) -> Option<(u64, &str, &str)> {
	let id = app.session.focus_id()?;
	let pane = app.session.pane(id)?;
	// A sign-in the chat shows meanwhile lifts the terminal's own deferral,
	// not the wait.
	if pane.handing_over() || pane.agent.launching && pane.unsendable() {
		return None;
	}
	// A Return typed after such a draft waits for omp to show it
	// ([`super::composer::hold`]).
	if app
		.stage
		.surfaces(id)
		.is_some_and(super::surface::Views::unsent)
	{
		return None;
	}
	let term = pane.term.as_ref()?;
	let surface = term
		.screen()
		.surfaces()
		.live()
		.filter(|s| s.listens() && s.state() == SurfaceState::Live && !term.input_held())?;
	Some((id, surface.id(), composer(surface)?))
}

/// Whether the focused pane's chat can show what its session changed.
pub(super) fn available(app: &Tern) -> bool {
	target(app).is_some()
}

/// Opens the view in the focused chat and gives it the keyboard, or says that
/// it can't.
pub(super) fn open(app: &mut Tern) {
	let Some((pane, surface, node)) = target(app) else {
		refuse(app);
		return;
	};
	let event = json!({"ev": "action", "sf": surface, "id": node, "act": "changes.open"});
	if let Some((term, views)) = app
		.session
		.pane_mut(pane)
		.and_then(|p| p.term.as_mut())
		.zip(app.stage.surfaces_only_mut(pane))
	{
		views.send_event(term, event);
	}
	stage::focus_grid(app);
}

/// Says that the view can't open now: what was pressed showed before the chat
/// stopped offering it.
pub(super) fn refuse(app: &mut Tern) {
	touch::haptic(app, Haptic::Warning);
	let name = Command::SessionChanges.label();
	let text = stencil_i18n::tr!("widgets.draw.not_available", name = name.as_ref());
	// A warning shows even while an Undo toast is up.
	stencil_kit::toast_level(&mut app.ui, stencil_kit::ToastLevel::Warning, &text, "");
}

#[cfg(all(test, native))]
mod tests {
	use std::sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	};

	use parking_lot::Mutex;
	use serde_json::{Value, json};
	use stencil_ui::{
		EditCommand, InputEvent, Key, KeyPress, Modifiers, NodeId, Pointer, PointerButton,
		PointerType,
		css::{Length, Property, Value as Css},
		gfx::Vec2,
	};

	use super::available;
	use crate::{
		session::Session,
		settings::{Binding, Layout, Settings},
		view::{
			Tern,
			commands::Command,
			composer, files, keymap, palette, phone, phone_actions, phone_search, phone_sheet, stage,
			stage::tests::{Asleep, asleep},
			surface::omp_chat,
		},
	};

	/// A program's far end: what it was sent, and whether its link is lost.
	#[derive(Clone, Default)]
	struct Far {
		sent: Arc<Mutex<Vec<u8>>>,
		lost: Arc<AtomicBool>,
	}

	impl stencil_term::Link for Far {
		fn write(&mut self, bytes: &[u8]) {
			self.sent.lock().extend_from_slice(bytes);
		}

		fn resize(&mut self, _: u16, _: u16, _: u16, _: u16) {}

		fn paste(&mut self, text: &str, _: Vec<(String, Vec<u8>)>) {
			self.write(text.as_bytes());
		}

		fn exit_status(&mut self) -> Option<i32> {
			None
		}

		fn holds_input(&self) -> bool {
			self.lost.load(Ordering::Relaxed)
		}

		fn clear(&mut self) {}
	}

	impl Far {
		/// What was sent since the last call.
		fn take(&self) -> String {
			String::from_utf8(std::mem::take(&mut *self.sent.lock())).expect("text")
		}

		/// The events the program acts on among what was sent since the last
		/// call, and whatever is no event at all.
		fn acts(&self) -> Vec<Value> {
			self
				.take()
				.split("\x1b\\")
				.filter(|part| !part.is_empty())
				.map(|part| {
					part
						.strip_prefix("\x1b_tsp;e;")
						.and_then(|body| serde_json::from_str(body).ok())
						.unwrap_or_else(|| json!(part))
				})
				.filter(|e: &Value| {
					!matches!(e["ev"].as_str(), Some("ack" | "checkout" | "focus" | "resize"))
				})
				.collect()
		}
	}

	/// An app whose focused pane shows an omp chat, its composer given `props`.
	fn chat(props: &Value) -> (Tern, u64, Far) {
		chat_in(Settings::default(), props)
	}

	/// A chat that offers the view and the Agent Inspector, which is on.
	fn inspected(layout: Layout) -> (Tern, u64, Far) {
		let settings = Settings { layout, agent_inspector: true, ..Settings::default() };
		let (mut app, pane, far) = chat_in(settings, &json!({"changes": true}));
		says(&mut app, pane, &[(
			"f",
			json!({"sf": "s:1", "s": 92, "ops": [
				["add", "tray", "dock", null, {"id": "tray", "k": "col", "p": {"role": "omp.tray"}}]
			]}),
		)]);
		(app, pane, far)
	}

	fn chat_in(settings: Settings, props: &Value) -> (Tern, u64, Far) {
		let settings = Settings { shell: String::from("/bin/sh"), ..settings };
		let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
		app.session.set_wake(stencil_thread::Wake::Noop);
		app.ui.set_viewport(1280.0, 800.0, 1.0);
		let pane = app.session.focus_id().unwrap();
		let far = Far::default();
		let mut term = omp_chat(json!({"text": "", "sendable": true}), far.clone());
		term.screen_mut().feed(&set(props));
		app.session.pane_mut(pane).unwrap().term = Some(term);
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		(app, pane, far)
	}

	fn set(props: &Value) -> Vec<u8> {
		let frame = json!({"sf": "s:1", "s": 90, "ops": [["set", "k", props]]});
		format!("\x1b_tsp;f;{frame}\x1b\\").into_bytes()
	}

	fn update(app: &mut Tern, pane: u64, props: &Value) {
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		term.screen_mut().feed(&set(props));
		app.render();
		app.stage.reclaim_terms(&mut app.session);
	}

	fn draft(app: &Tern, pane: u64) -> String {
		let term = app.session.pane(pane).unwrap().term.as_ref().unwrap();
		let doc = term.screen().surfaces().live().unwrap().doc();
		doc.get("k.line/input")
			.unwrap()
			.prop("text")
			.unwrap()
			.as_str()
			.unwrap()
			.to_owned()
	}

	/// omp shows `text` as the draft.
	fn write(app: &mut Tern, pane: u64, text: &str) {
		let frame = json!({"sf": "s:1", "s": 91, "ops": [
			["set", "k.line/input", {"text": text, "cursor": text.len()}]
		]});
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		term
			.screen_mut()
			.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
		app.render();
		app.stage.reclaim_terms(&mut app.session);
	}

	/// The program writes TSP `messages`.
	fn says(app: &mut Tern, pane: u64, messages: &[(&str, Value)]) {
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		for (verb, body) in messages {
			term
				.screen_mut()
				.feed(format!("\x1b_tsp;{verb};{body}\x1b\\").as_bytes());
		}
		settle(app);
	}

	/// omp covers its chat with the full view `role`, titled as its chat is.
	fn cover(app: &mut Tern, pane: u64, role: &str) {
		says(app, pane, &[
			(
				"o",
				json!({"id": "s:2", "mode": "screen", "inline": true, "title": "omp", "role": role}),
			),
			(
				"f",
				json!({"sf": "s:2", "s": 1, "ops": [
					["add", "main", "s:2", null, {"id": "main", "k": "col", "c": [
						{"id": "filter", "k": "input", "p": {"text": ""}}
					]}],
					["focus", "filter"]
				]}),
			),
		]);
	}

	fn uncover(app: &mut Tern, pane: u64) {
		says(app, pane, &[("x", json!({"id": "s:2", "keep": false}))]);
	}

	/// Renders and lays out what changed.
	fn settle(app: &mut Tern) {
		app.render();
		let now = app.ui.now + 1000.0;
		stencil_window::update(app, now);
		app.stage.reclaim_terms(&mut app.session);
	}

	/// The button: `None` hidden, else whether it is enabled.
	fn state(app: &Tern) -> Option<bool> {
		let button = app.ui.query_all(".tn-changes-t").unwrap()[0];
		app.ui
			.has_class(button, "offered")
			.then(|| app.ui.attr(button, "disabled").is_none())
	}

	fn button(app: &Tern) -> bool {
		state(app) == Some(true)
	}

	/// Where each of the tab bar's tools stands.
	fn tools(app: &mut Tern) -> Vec<Vec2> {
		let tools = app.ui.query_all(".tb-tools > .icon-btn").unwrap();
		tools
			.into_iter()
			.map(|n| app.ui.rect(n).raw().center())
			.collect()
	}

	/// Tells whether each tool's hover plate starts where the tool stands.
	fn plates_fit(app: &mut Tern) {
		let mut first = None;
		for node in app.ui.query_all(".tb-tools > .icon-btn").unwrap() {
			let rect = app.ui.rect(node).raw();
			if rect.w == 0.0 {
				continue;
			}
			let from = *first.get_or_insert(rect.x);
			let at = match app.ui.node(node).style().computed.var_length("--hp-x") {
				Some(Length::Px(px)) => px,
				None => 0.0,
				other => panic!("a plate's place in px, not {other:?}"),
			};
			assert!((rect.x - from - at).abs() < 0.5, "{} is not at {at}", rect.x - from);
		}
	}

	fn hover(app: &mut Tern, at: Vec2) {
		let (pointer, mods) = (Pointer::MOUSE, Modifiers::default());
		app.ui
			.handle_input(InputEvent::PointerMove { x: at.x, y: at.y, pointer, mods });
		settle(app);
	}

	/// What a button shows of the pointer, its transitions over.
	fn look(app: &mut Tern, node: NodeId) -> [Css; 4] {
		settle(app);
		settle(app);
		let style = &app.ui.node(node).style().computed;
		[Property::BackgroundColor, Property::Color, Property::Opacity, Property::Transform]
			.map(|p| style.get(p).clone())
	}

	fn place(app: &mut Tern) -> Vec2 {
		let button = app.ui.query_all(".tn-changes-t").unwrap()[0];
		app.ui.rect(button).raw().center()
	}

	/// The mouse clicks what stands at `at`, its `clicks`th in a row.
	fn click(app: &mut Tern, at: Vec2, clicks: u32) {
		let (x, y, pointer, mods) = (at.x, at.y, Pointer::MOUSE, Modifiers::default());
		let button = PointerButton::Primary;
		app.stage.lend_terms(&mut app.session);
		app.ui
			.handle_input(InputEvent::PointerDown { x, y, button, clicks, pointer, mods });
		app.ui
			.handle_input(InputEvent::PointerUp { x, y, button, pointer, mods });
		app.stage.reclaim_terms(&mut app.session);
		app.drain_deferred();
		app.stage.reclaim_terms(&mut app.session);
	}

	fn press(app: &mut Tern, selector: &str) {
		let node = app.ui.query_all(selector).unwrap()[0];
		assert!(app.ui.click(node));
		app.drain_deferred();
	}

	fn is_open_action(events: &[Value]) {
		assert_eq!(events, [json!({"ev": "action", "sf": "s:1", "id": "k", "act": "changes.open"})]);
	}

	#[test]
	fn only_a_chat_that_says_it_has_the_view_is_offered_it() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		assert!(button(&app) && Command::SessionChanges.available(&app));

		// omp came back as a version without the view.
		update(&mut app, pane, &json!({"changes": null}));
		assert!(!button(&app) && !Command::SessionChanges.available(&app));
		far.take();
		Command::SessionChanges.run(&mut app);
		assert_eq!(far.acts(), [] as [Value; 0], "a late press types nothing");

		update(&mut app, pane, &json!({"changes": true}));
		assert!(button(&app));
		app.session.new_tab();
		app.render();
		assert!(!button(&app) && !available(&app), "a shell has no session");
	}

	#[test]
	fn another_agents_chat_is_not_offered_it() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		let mut screen = stencil_term::Screen::with_config(160, 48, stencil_term::Config {
			surfaces: true,
			..stencil_term::Config::default()
		});
		for (verb, body) in [
			("q", json!({"q": "hello", "v": [1], "app": "claude", "features": ["send"]})),
			("o", json!({"id": "acp", "mode": "inline", "chat": true})),
			(
				"f",
				json!({"sf": "acp", "s": 1, "ops": [
					["add", "dock", "acp", null, {"id": "dock", "k": "col", "c": [
						{"id": "composer", "k": "col", "p": {"composerPart": "composer"}, "c": [
							{"id": "input", "k": "editor", "p": {"text": "", "sendable": true}}
						]}
					]}]
				]}),
			),
		] {
			screen.feed(format!("\x1b_tsp;{verb};{body}\x1b\\").as_bytes());
		}
		assert!(
			screen
				.surfaces()
				.live()
				.unwrap()
				.doc()
				.get("composer")
				.is_some()
		);
		let term = stencil_term::Terminal::remote(screen, far, &stencil_term::Inbox::new());
		app.session.pane_mut(pane).unwrap().term = Some(term);
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		assert!(!button(&app) && !Command::SessionChanges.available(&app));
	}

	#[test]
	fn a_press_sends_one_action_and_leaves_the_draft_even_while_omp_works() {
		for tone in [Value::Null, json!("pending")] {
			let (mut app, pane, far) = chat(&json!({"changes": true, "tone": tone}));
			update(&mut app, pane, &json!({"changes": true, "tone": tone}));
			write(&mut app, pane, "half a thought");
			far.take();
			press(&mut app, ".tn-changes-t");
			is_open_action(&far.acts());
			app.stage.reclaim_terms(&mut app.session);
			assert_eq!(draft(&app, pane), "half a thought");
		}
	}

	/// Typed over a selection, the text is on its way to omp as an `edit`.
	#[test]
	fn an_edit_omp_has_yet_to_confirm_is_neither_repeated_nor_dropped() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		write(&mut app, pane, "half a thought");
		stage::focus_grid(&mut app);
		assert!(composer::run(&mut app, EditCommand::SelectAll));
		assert!(composer::insert(&mut app, "a new one"));
		app.stage.reclaim_terms(&mut app.session);
		let sent = far.acts();
		assert_eq!(
			(sent.len(), &sent[0]["ev"], &sent[0]["text"]),
			(1, &json!("edit"), &json!("a new one"))
		);
		press(&mut app, ".tn-changes-t");
		is_open_action(&far.acts());
	}

	#[test]
	fn a_chat_on_another_host_is_offered_it_while_its_link_holds() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		app.session.pane_mut(pane).unwrap().dir.host = Some(String::from("studio.lan"));
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		assert!(button(&app));
		far.take();
		Command::SessionChanges.run(&mut app);
		is_open_action(&far.acts());

		app.stage.reclaim_terms(&mut app.session);
		far.lost.store(true, Ordering::Relaxed);
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		assert_eq!(state(&app), Some(false));
		assert!(!Command::SessionChanges.available(&app));
		Command::SessionChanges.run(&mut app);
		assert_eq!(far.acts(), [] as [Value; 0], "nothing waits to open later");
	}

	/// Typed while the link was lost, a prompt goes once omp shows its text: a
	/// view that opened first would get the Return.
	#[test]
	fn a_prompt_sent_with_the_link_lost_reaches_omp_before_the_view_can_open() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		write(&mut app, pane, "half");
		settle(&mut app);
		stage::focus_grid(&mut app);
		far.lost.store(true, Ordering::Relaxed);
		settle(&mut app);
		app.stage.lend_terms(&mut app.session);
		app.ui
			.handle_input(InputEvent::Text(String::from(" a thought")));
		app.stage.reclaim_terms(&mut app.session);
		settle(&mut app);
		// The window says before the next input what the grid holds.
		let now = app.ui.now;
		stencil_window::Doc::tick(&mut app, now);
		app.stage.reclaim_terms(&mut app.session);
		far.take();
		app.stage.lend_terms(&mut app.session);
		app.ui.handle_input(InputEvent::KeyDown {
			key:      Key::Enter,
			mods:     Modifiers::default(),
			repeat:   false,
			physical: Default::default(),
		});
		app.stage.reclaim_terms(&mut app.session);
		settle(&mut app);
		assert_eq!(state(&app), Some(false));
		assert_eq!(far.acts(), [] as [Value; 0], "the Return waits");

		far.lost.store(false, Ordering::Relaxed);
		settle(&mut app);
		let sent = far.acts();
		let sent: Vec<_> = sent.iter().map(|e| (&e["ev"], &e["text"])).collect();
		assert_eq!(sent, [(&json!("edit"), &json!("half a thought"))], "it still waits");
		press(&mut app, ".tn-changes-t");
		Command::SessionChanges.run(&mut app);
		assert_eq!(far.acts(), [] as [Value; 0]);
		assert_eq!(state(&app), Some(false));
		app.stage.reclaim_terms(&mut app.session);

		let shown = json!({"text": "half a thought", "cursor": 14});
		says(&mut app, pane, &[(
			"f",
			json!({"sf": "s:1", "s": 92, "ops": [["set", "k.line/input", shown]]}),
		)]);
		assert_eq!(far.acts(), [json!("\r")], "the Return goes first");
		assert_eq!(state(&app), Some(true));
		press(&mut app, ".tn-changes-t");
		is_open_action(&far.acts());
	}

	/// omp may take such a draft its own way: it settles without another frame.
	#[test]
	fn a_draft_omp_never_shows_does_not_keep_the_button_disabled() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		write(&mut app, pane, "half");
		settle(&mut app);
		stage::focus_grid(&mut app);
		far.lost.store(true, Ordering::Relaxed);
		settle(&mut app);
		assert!(composer::insert(&mut app, " a thought"));
		app.stage.reclaim_terms(&mut app.session);
		far.lost.store(false, Ordering::Relaxed);
		settle(&mut app);
		assert_eq!(state(&app), Some(false));
		for _ in 0..2 {
			let now = app.ui.now + 6000.0;
			stencil_window::update(&mut app, now);
			app.stage.reclaim_terms(&mut app.session);
		}
		app.poll();
		assert_eq!(state(&app), Some(true));
	}

	/// omp has that draft: the view leaves it as it is.
	#[test]
	fn a_draft_omp_shows_does_not_disable_the_button_when_the_link_is_back() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		write(&mut app, pane, "half a thought");
		settle(&mut app);
		far.lost.store(true, Ordering::Relaxed);
		settle(&mut app);
		assert_eq!(state(&app), Some(false));
		far.lost.store(false, Ordering::Relaxed);
		settle(&mut app);
		assert_eq!(state(&app), Some(true));
		far.take();
		press(&mut app, ".tn-changes-t");
		is_open_action(&far.acts());
		app.stage.reclaim_terms(&mut app.session);
		assert_eq!(draft(&app, pane), "half a thought");
	}

	#[test]
	fn a_double_click_opens_the_view_once_and_reaches_nothing_else() {
		// The second click comes after omp's view shows, or before.
		for shown in [true, false] {
			let (mut app, pane, far) = chat(&json!({"changes": true}));
			settle(&mut app);
			let files = files::is_open(&app);
			let at = place(&mut app);
			far.take();
			click(&mut app, at, 1);
			if shown {
				cover(&mut app, pane, "omp.app.session-changes");
			}
			click(&mut app, at, 2);
			is_open_action(&far.acts());
			assert_eq!(files::is_open(&app), files);
			if !shown {
				cover(&mut app, pane, "omp.app.session-changes");
			}

			// Nor does a later click, which leaves the keys with the view.
			let keys = app.ui.focused();
			assert!(keys.is_some());
			click(&mut app, at, 1);
			assert_eq!(far.acts(), [] as [Value; 0]);
			assert_eq!((files::is_open(&app), app.ui.focused()), (files, keys));
		}
	}

	#[test]
	fn the_tools_stay_where_they_are_while_a_view_covers_the_chat() {
		for role in ["omp.app.session-changes", "omp.app.git"] {
			let (mut app, pane, _) = chat(&json!({"changes": true}));
			settle(&mut app);
			let before = tools(&mut app);
			assert_eq!(state(&app), Some(true));
			cover(&mut app, pane, role);
			assert_eq!(state(&app), Some(false), "{role}");
			assert!(!Command::SessionChanges.available(&app));
			assert_eq!(tools(&mut app), before, "{role}");
			uncover(&mut app, pane);
			assert_eq!(state(&app), Some(true), "{role}");
			assert_eq!(tools(&mut app), before, "{role}");
		}
	}

	#[test]
	fn a_double_click_in_the_float_pill_splits_nothing_beside_the_agent_inspector() {
		let (mut app, pane, far) = inspected(Layout::Float);
		let before = tools(&mut app);
		plates_fit(&mut app);
		let inspector = app.ui.query_all(".tn-insp-t").unwrap()[0];
		assert!(app.ui.rect(inspector).raw().w > 0.0, "the inspector's button shows");
		let button = app.ui.query_all(".tn-changes-t").unwrap()[0];
		let rect = app.ui.rect(button).raw();
		let at = Vec2::new(rect.x + rect.w * 0.75, rect.center().y);
		far.take();
		click(&mut app, at, 1);
		cover(&mut app, pane, "omp.app.session-changes");
		assert_eq!(tools(&mut app), before);
		plates_fit(&mut app);
		click(&mut app, at, 2);
		is_open_action(&far.acts());
		assert_eq!(app.session.tab().unwrap().root.leaves(), [pane], "no split");

		// The inspector's button is there for its place alone.
		click(&mut app, before[1], 1);
		assert!(app.session.window_chrome().agent_inspector);
		uncover(&mut app, pane);
		assert_eq!(tools(&mut app), before);
		click(&mut app, before[1], 1);
		assert!(!app.session.window_chrome().agent_inspector, "it works again over the chat");

		// Asleep, the chat keeps both buttons too.
		Command::AgentInspector.run(&mut app);
		app.stage.reclaim_terms(&mut app.session);
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		assert!(term.screen_mut().hibernate_live_surfaces());
		settle(&mut app);
		assert_eq!(state(&app), Some(false));
		assert!(app.ui.rect(inspector).raw().w > 0.0);
		assert!(app.ui.attr(inspector, "disabled").is_some());
	}

	#[test]
	fn a_disabled_button_does_not_answer_the_pointer() {
		for layout in [Layout::Dock, Layout::Float, Layout::Tiles] {
			let (mut app, pane, _) = inspected(layout);
			cover(&mut app, pane, "omp.app.session-changes");
			for selector in [".tn-changes-t", ".tn-insp-t"] {
				let button = app.ui.query_all(selector).unwrap()[0];
				let rest = look(&mut app, button);
				// The dock's tools rise while the pointer is on its strip.
				let strip = app.ui.query_all(".tb-in").unwrap()[0];
				let strip = app.ui.rect(strip).raw().center();
				hover(&mut app, strip);
				let at = app.ui.rect(button).raw().center();
				hover(&mut app, at);
				assert!(app.ui.hovered_within(button).is_some(), "{layout:?} {selector}");
				assert_eq!(look(&mut app, button), rest, "{layout:?} {selector} hovered");
				let (x, y, pointer, mods) = (at.x, at.y, Pointer::MOUSE, Modifiers::default());
				let primary = PointerButton::Primary;
				app.ui.handle_input(InputEvent::PointerDown {
					x,
					y,
					button: primary,
					clicks: 1,
					pointer,
					mods,
				});
				assert_eq!(look(&mut app, button), rest, "{layout:?} {selector} pressed");
				app.ui
					.handle_input(InputEvent::PointerUp { x, y, button: primary, pointer, mods });
				settle(&mut app);
			}
		}
	}

	/// The pane's keys are another program's then: it would read the action
	/// as typed text.
	#[test]
	fn a_chat_that_handed_its_pane_to_an_editor_is_sent_nothing() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		says(&mut app, pane, &[("f", json!({"sf": "s:1", "s": 92, "ops": [["suspend"]]}))]);
		assert_eq!(state(&app), Some(false));
		assert!(!Command::SessionChanges.available(&app));
		far.take();
		press(&mut app, ".tn-changes-t");
		Command::SessionChanges.run(&mut app);
		assert_eq!(far.acts(), [] as [Value; 0]);

		app.stage.reclaim_terms(&mut app.session);
		says(&mut app, pane, &[("f", json!({"sf": "s:1", "s": 93, "ops": [["resume"]]}))]);
		assert_eq!(state(&app), Some(true));
	}

	/// The view would take the keys the prompt waits for: sent ahead, it holds
	/// the prompt back until it closes.
	#[test]
	fn a_prompt_sent_asleep_reaches_omp_before_the_view_can_open() {
		let Asleep { mut app, pane, .. } = asleep();
		assert!(composer::insert(&mut app, "first"));
		assert!(composer::key(&mut app, &KeyPress::new(Key::Enter, Modifiers::default())));
		let far = Far::default();
		let mut term = omp_chat(json!({"text": "", "sendable": false}), far.clone());
		term.screen_mut().feed(&set(&json!({"changes": true})));
		let p = app.session.pane_mut(pane).unwrap();
		p.hibernated = false;
		p.waking = false;
		p.hibernate_meta = None;
		p.install_mirror(term);
		app.session.poll();
		settle(&mut app);
		let waits = |app: &mut Tern| {
			assert_eq!(state(app), Some(false));
			assert!(!Command::SessionChanges.available(app));
			far.take();
			press(app, ".tn-changes-t");
			Command::SessionChanges.run(app);
			assert_eq!(far.acts(), [] as [Value; 0]);
			app.stage.reclaim_terms(&mut app.session);
		};
		waits(&mut app);

		// A sign-in takes the keys meanwhile; the prompt still waits.
		says(&mut app, pane, &[(
			"f",
			json!({"sf": "s:1", "s": 92, "ops": [
				["add", "auth", "dock", null, {"id": "auth", "k": "col", "p": {"role": "omp.dock.dialog"}}]
			]}),
		)]);
		app.session.poll();
		settle(&mut app);
		let term = app.session.pane(pane).unwrap().term.as_ref().unwrap();
		assert!(!term.deferring_input());
		waits(&mut app);

		says(&mut app, pane, &[(
			"f",
			json!({"sf": "s:1", "s": 93, "ops": [
				["del", "auth"],
				["set", "k.line/input", {"sendable": true}]
			]}),
		)]);
		far.take();
		app.session.poll();
		let sent = far.acts();
		let sent: Vec<_> = sent.iter().map(|e| (&e["ev"], &e["text"])).collect();
		let text = json!("first");
		assert_eq!(sent, [(&json!("edit"), &text), (&json!("send"), &text)]);
		settle(&mut app);
		assert_eq!(state(&app), Some(true));
		far.take();
		press(&mut app, ".tn-changes-t");
		is_open_action(&far.acts());
	}

	/// The grid holds a Return typed as the agent started: a view that opened
	/// first would get it.
	#[test]
	fn a_starting_chat_takes_what_was_typed_before_the_view_can_open() {
		let (mut app, pane, far) = chat(&json!({"changes": true}));
		let sendable = |app: &mut Tern, seq: u64, on: bool| {
			let ops = json!([["set", "k.line/input", {"sendable": on}]]);
			says(app, pane, &[("f", json!({"sf": "s:1", "s": seq, "ops": ops}))]);
		};
		app.session.pane_mut(pane).unwrap().agent.launching = true;
		sendable(&mut app, 92, false);
		assert_eq!(state(&app), Some(false));
		far.take();
		Command::SessionChanges.run(&mut app);
		assert_eq!(far.acts(), [] as [Value; 0]);
		app.stage.reclaim_terms(&mut app.session);

		sendable(&mut app, 93, true);
		assert_eq!(state(&app), Some(true));
	}

	#[test]
	fn a_covered_chats_button_goes_with_omp_its_flag_or_the_pane() {
		let covered = || {
			let (mut app, pane, _) = chat(&json!({"changes": true}));
			cover(&mut app, pane, "omp.app.session-changes");
			assert_eq!(state(&app), Some(false));
			(app, pane)
		};

		// omp is killed: the shell's next prompt ends its surfaces.
		let (mut app, pane) = covered();
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		term
			.screen_mut()
			.feed(b"\x1b]133;D;137\x07\x1b]133;A\x07$ \x1b]133;B\x07");
		settle(&mut app);
		assert_eq!(state(&app), None);

		// The chat comes back without the flag.
		let (mut app, pane) = covered();
		uncover(&mut app, pane);
		update(&mut app, pane, &json!({"changes": null}));
		assert_eq!(state(&app), None);

		// Another pane has the focus.
		let (mut app, _) = covered();
		app.session.new_tab();
		app.render();
		assert_eq!(state(&app), None);
	}

	#[test]
	fn the_phones_tiles_stand_three_in_a_row_only_with_session_changes() {
		for (props, columns) in [(json!({}), 4), (json!({"changes": true}), 3)] {
			let (mut app, ..) = chat(&props);
			app.ui.set_viewport(390.0, 844.0, 3.0);
			phone::Script::Phone(None)
				.run(&mut app)
				.expect("the phone shell");
			app.render();
			app.stage.reclaim_terms(&mut app.session);
			phone_actions::open(&mut app);
			let grid = app.ui.query_all(".ps-actions .ps-tiles").unwrap()[0];
			if app.ui.children(grid).len() == 4 {
				phone_sheet::Tile::new("Another", tern_icons::Icon::Files).mount(&mut app.ui, grid);
			}
			settle(&mut app);
			let tops: Vec<f32> = app
				.ui
				.children(grid)
				.to_vec()
				.into_iter()
				.map(|n| app.ui.rect(n).raw().y)
				.collect();
			assert_eq!(tops.len(), 5);
			assert_eq!(tops.iter().filter(|&&y| y == tops[0]).count(), columns);
		}
	}

	#[test]
	fn the_phones_sheet_has_a_tile_for_it() {
		for (props, tiles) in [(json!({}), 0), (json!({"changes": true}), 1)] {
			let (mut app, _, far) = chat(&props);
			app.ui.set_viewport(390.0, 844.0, 3.0);
			phone::Script::Phone(None)
				.run(&mut app)
				.expect("the phone shell");
			app.render();
			app.stage.reclaim_terms(&mut app.session);
			phone_actions::open(&mut app);
			let tile = ".ps-tile[data-key='session-changes']";
			assert_eq!(app.ui.query_all(tile).unwrap().len(), tiles);
			if tiles == 1 {
				far.take();
				press(&mut app, tile);
				is_open_action(&far.acts());
			}
		}
	}

	/// omp redraws its composer with `props`: new screen contents, and
	/// nothing the session counts as a change.
	fn stream(app: &mut Tern, pane: u64, props: &Value) {
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		term.screen_mut().feed(&set(props));
		app.wakes.screens_stale = true;
		app.render_stale_screens();
		app.stage.reclaim_terms(&mut app.session);
	}

	fn on_phone(props: &Value) -> (Tern, u64, Far) {
		let (mut app, pane, far) = chat(props);
		app.ui.set_viewport(390.0, 844.0, 3.0);
		phone::Script::Phone(None)
			.run(&mut app)
			.expect("the phone shell");
		settle(&mut app);
		(app, pane, far)
	}

	const TILE: &str = ".ps-tile[data-key='session-changes']";

	/// How many Changes tiles the open sheet has, and its tiles in a row.
	fn tiles(app: &mut Tern) -> (usize, usize) {
		assert!(phone_sheet::is_open(app));
		let now = app.ui.now + 1000.0;
		stencil_window::update(app, now);
		app.stage.reclaim_terms(&mut app.session);
		let grid = app.ui.query_all(".ps-actions .ps-tiles").unwrap()[0];
		let children = app.ui.children(grid).to_vec();
		let mut lefts: Vec<_> = children
			.into_iter()
			.map(|n| app.ui.rect(n).raw().x.to_bits())
			.collect();
		lefts.sort_unstable();
		lefts.dedup();
		(app.ui.query_all(TILE).unwrap().len(), lefts.len())
	}

	#[test]
	fn an_open_palette_follows_the_flag_and_nothing_else_omp_streams() {
		let row = String::from("Session changes");
		let (mut app, pane, _) = chat(&json!({"changes": true}));
		palette::open(&mut app);
		palette::set_query(&mut app, "session changes");
		let name = |app: &mut Tern, name: &str| app.session.spaces[0].name = name.into();
		name(&mut app, "Session changes one");
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		let has = |app: &Tern, label: &str| palette::listed(app).0.iter().any(|l| l == label);
		assert!(has(&app, &row) && has(&app, "Session changes one"));

		// The name tells whether the rows were listed anew.
		name(&mut app, "Session changes two");
		stream(&mut app, pane, &json!({"changes": true, "tone": "pending"}));
		assert!(has(&app, "Session changes one"), "a streamed frame lists nothing");

		stream(&mut app, pane, &json!({"changes": null}));
		assert!(!has(&app, &row) && has(&app, "Session changes two"));
		name(&mut app, "Session changes three");
		stream(&mut app, pane, &json!({"changes": null, "tone": null}));
		assert!(has(&app, "Session changes two"), "nor without the flag");

		stream(&mut app, pane, &json!({"changes": true}));
		assert!(has(&app, &row));
		assert!(palette::is_open(&app));
		assert_eq!(palette::query(&app), "session changes");
	}

	#[test]
	fn the_palettes_highlight_stays_on_its_row_as_session_changes_comes_and_goes() {
		let row = Some(String::from("Session changes"));
		let (mut app, pane, _) = chat(&json!({"changes": true}));
		palette::open_commands(&mut app);
		palette::set_query(&mut app, "session");
		let list = app.palette.handle.unwrap().list(&app.ui).unwrap();
		let at = |app: &Tern, label: &Option<String>| {
			palette::listed(app)
				.0
				.iter()
				.position(|l| Some(l) == label.as_ref())
		};
		let select = |app: &mut Tern, n| {
			assert!(list.select_source(&mut app.ui, n, stencil_kit::ListboxReveal::None));
		};
		let gone = at(&app, &row).unwrap();
		let count = palette::listed(&app).0.len();
		let other = (gone + 1) % count;
		select(&mut app, other);
		let kept = palette::listed(&app).1;
		stream(&mut app, pane, &json!({"changes": null}));
		assert_eq!(palette::listed(&app).1, kept);
		stream(&mut app, pane, &json!({"changes": true}));
		assert_eq!(palette::listed(&app).1, kept);

		// Its own highlight goes to a row that is still there.
		let gone = at(&app, &row).unwrap();
		select(&mut app, gone);
		stream(&mut app, pane, &json!({"changes": null}));
		let (rows, selected) = palette::listed(&app);
		assert_eq!(selected.as_ref(), rows.get(gone).or_else(|| rows.last()));
		assert!(selected.is_some());

		// The one row there is takes it.
		palette::set_query(&mut app, "session changes");
		stream(&mut app, pane, &json!({"changes": true}));
		assert!(palette::listed(&app).1.is_some());
	}

	#[test]
	fn an_open_palette_drops_the_row_of_a_chat_that_sleeps_or_loses_its_link() {
		let row = String::from("Session changes");
		for sleeps in [true, false] {
			let (mut app, pane, far) = chat(&json!({"changes": true}));
			palette::open(&mut app);
			palette::set_query(&mut app, "session changes");
			assert!(palette::listed(&app).0.contains(&row));
			if sleeps {
				let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
				assert!(term.screen_mut().hibernate_live_surfaces());
			} else {
				far.lost.store(true, Ordering::Relaxed);
			}
			settle(&mut app);
			assert!(!palette::listed(&app).0.contains(&row), "asleep: {sleeps}");
			if !sleeps {
				far.lost.store(false, Ordering::Relaxed);
				settle(&mut app);
				assert!(palette::listed(&app).0.contains(&row));
			}
		}
	}

	#[test]
	fn the_open_sheets_tile_and_columns_follow_the_chat() {
		let (mut app, pane, far) = on_phone(&json!({"changes": true}));
		phone_actions::open(&mut app);
		assert_eq!(tiles(&mut app), (1, 3));
		stream(&mut app, pane, &json!({"changes": null}));
		assert_eq!(tiles(&mut app), (0, 4));
		stream(&mut app, pane, &json!({"changes": true}));
		assert_eq!(tiles(&mut app), (1, 3));

		far.lost.store(true, Ordering::Relaxed);
		app.render();
		assert_eq!(tiles(&mut app), (0, 4));
		far.lost.store(false, Ordering::Relaxed);
		app.render();
		assert_eq!(tiles(&mut app), (1, 3));

		// The keys stay in the sheet as the tile that has them goes.
		let tile = app.ui.query_all(TILE).unwrap()[0];
		app.ui.focus(tile);
		let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
		assert!(term.screen_mut().hibernate_live_surfaces());
		app.render();
		assert_eq!(tiles(&mut app), (0, 4));
		let focused = app.ui.focused().expect("the sheet has the keys");
		assert!(app.ui.has_class(focused, "ps-sheet"));
	}

	#[test]
	fn a_tile_pressed_as_the_flag_goes_keeps_the_sheet_and_says_so() {
		for detent in [phone_sheet::Detent::Medium, phone_sheet::Detent::Large] {
			let (mut app, pane, far) = on_phone(&json!({"changes": true}));
			phone_actions::open(&mut app);
			phone_sheet::set_detent(&mut app, detent);
			assert_eq!(tiles(&mut app), (1, 3));
			let tile = app.ui.query_all(TILE).unwrap()[0];
			let at = app.ui.rect(tile).raw().center();
			far.take();
			let finger = Pointer { kind: PointerType::Touch, id: 1, primary: true, ..Pointer::MOUSE };
			let (x, y, pointer, mods) = (at.x, at.y, finger, Modifiers::default());
			let button = PointerButton::Primary;
			app.ui
				.handle_input(InputEvent::PointerDown { x, y, button, clicks: 1, pointer, mods });
			app.drain_deferred();
			stream(&mut app, pane, &json!({"changes": null}));
			assert_eq!(app.ui.query_all(TILE).unwrap(), [tile], "it stays under the finger");
			app.ui
				.handle_input(InputEvent::PointerUp { x, y, button, pointer, mods });
			app.drain_deferred();
			assert_eq!(far.acts(), [] as [Value; 0]);
			// The sheet comes down, then the toast finds its room.
			for _ in 0..3 {
				assert_eq!(tiles(&mut app), (0, 4));
			}
			let toast = app.ui.query_all(".toast").unwrap()[0];
			assert_eq!(app.ui.text_content(toast).trim(), "Session changes: not available");
			assert!(!app.ui.has_class(toast, "held"), "{detent:?}: the toast shows");
		}
	}

	#[test]
	fn the_phones_search_follows_the_flag_while_it_lists() {
		let (mut app, pane, _) = on_phone(&json!({"changes": true}));
		phone_search::open(&mut app);
		let field = app.ui.query_all(".dw-qi").unwrap()[0];
		app.ui.set_input_value(field, "session changes");
		app.render();
		app.stage.reclaim_terms(&mut app.session);
		let listed = |app: &Tern| {
			let hits = app.ui.query_all(".dw-hit .dw-tt").unwrap();
			hits
				.into_iter()
				.any(|n| app.ui.text_content(n) == "Session changes")
		};
		assert!(listed(&app));
		stream(&mut app, pane, &json!({"changes": null}));
		assert!(!listed(&app));
		stream(&mut app, pane, &json!({"changes": true}));
		assert!(listed(&app));
	}

	#[test]
	fn the_buttons_tooltip_follows_its_shortcut() {
		let (mut app, ..) = chat(&json!({"changes": true}));
		let button = app.ui.query_all(".tn-changes-t").unwrap()[0];
		let title = |app: &Tern| {
			let title = app.ui.attr(button, "title").and_then(|title| title.text());
			title.map(String::from)
		};
		assert_eq!(title(&app).as_deref(), Some("Session changes"));
		let mut settings = Settings::default();
		settings
			.keybinds
			.insert("f9".into(), Binding::One("session_changes".into()));
		assert!(keymap::apply(&settings, app.plugins.keys()).is_empty());
		app.render();
		let bound = title(&app);
		let _ = keymap::apply(&Settings::default(), app.plugins.keys());
		assert_eq!(bound.as_deref(), Some("Session changes  F9"));
	}
}
