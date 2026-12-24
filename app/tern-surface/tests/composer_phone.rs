//! A chat's composer on a phone: a finger held on it lists the session's
//! agents on a menu rising out of it (Paste without agents), and its one row
//! holds +, the model with the context's ring, the microphone and Send or Stop.

use serde_json::{Value, json};
use stencil_ui::{NodeId, css::Property};
use tern_surface::{
	Chat, EditOp, Output,
	view::{ComposerAct, ComposerMenu},
};

use crate::support::Pane;

/// A phone pane whose dock holds `extra` (omp's activity line, its pill, its
/// tray) before the composer, whose bar holds the usage.
fn phone(extra: Vec<Value>) -> Pane {
	let mut p = Pane::new();
	p.phone = true;
	let mut dock = extra;
	dock.push(json!({"id": "g", "k": "col", "c": [
		{"id": "n", "k": "col", "p": {"role": "omp.editor"}, "c": [
			{"id": "n.input", "k": "editor", "p": {"text": ""}},
			{"id": "n.bar", "k": "row", "p": {"role": "omp.composer.bar"}, "c": [
				{"id": "n.usage", "k": "text", "p": {"role": "omp.composer.usage", "text": "$0.37"}},
			]},
		]},
	]}));
	p.frame(json!([
		["add", "main", "s1", null, {"id": "main", "k": "col"}],
		["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": dock}],
		["focus", "n.input"],
	]));
	p.sync();
	p.sync();
	p
}

/// omp's tray with a card per agent in `agents` (id, status), which opens the
/// hub on `agents.open` (`hub`).
fn tray(agents: &[(&str, &str)]) -> Value {
	let mut node = old_tray(agents);
	node["p"]["hub"] = json!(true);
	node
}

/// [`tray`] as an omp from before its tray opened the hub sends it.
fn old_tray(agents: &[(&str, &str)]) -> Value {
	let cards: Vec<Value> = agents
		.iter()
		.map(|(id, status)| {
			json!({"id": id, "k": "col", "p": {"role": "omp.tray.card", "item": "agent", "ref": id,
				"status": status}, "c": [
				{"id": format!("{id}.name"), "k": "text", "p": {"role": "omp.tray.name", "text": id}},
			]})
		})
		.collect();
	json!({"id": "tray", "k": "col", "p": {"role": "omp.tray"}, "c": cards})
}

/// omp's running-work pill, its agents segment opening the hub.
fn pill() -> Value {
	json!({"id": "hud", "k": "row", "p": {"role": "omp.hud"}, "c": [
		{"id": "hud.pill", "k": "row", "p": {"role": "omp.hud.pill"}, "c": [
			{"id": "seg", "k": "row", "p": {"role": "omp.hud.seg", "actions": {"click": "agents.open"}}, "c": [
				{"id": "seg.icon", "k": "icon", "p": {"name": "users"}},
				{"id": "seg.count", "k": "text", "p": {"text": "2"}},
			]},
		]},
	]})
}

/// A menu a hold raised: the node it is for, its rows' actions, and what it
/// rises out of.
struct Held {
	node: String,
	acts: Vec<String>,
	from: Option<NodeId>,
}

/// Holds the composer's bar and lifts; the menu that raised, if one did, and
/// whether the field's menu (Paste) was asked for.
fn hold(p: &mut Pane) -> (Option<Held>, bool) {
	let at = p.middle(p.el("n.bar").expect("bar drawn"));
	p.view.take();
	p.hold_at(at);
	p.lift(at);
	let out = p.view.take();
	let paste = out.iter().any(|o| matches!(o, Output::FieldMenu { .. }));
	let held = out.into_iter().find_map(|o| match o {
		Output::Menu { node, items, from, .. } => {
			Some(Held { node, acts: items.into_iter().map(|i| i.act).collect(), from })
		},
		_ => None,
	});
	(held, paste)
}

/// The agents a menu lists to jump to, in order.
fn listed(held: &Held) -> Vec<&str> {
	held
		.acts
		.iter()
		.filter_map(|a| a.strip_prefix("agent:open:"))
		.collect()
}

#[test]
fn holding_the_composer_lists_the_agents_running_first_on_a_menu_rising_out_of_it() {
	let mut p =
		phone(vec![tray(&[("a", "running"), ("b", "failed"), ("c", "running"), ("d", "done")])]);
	let composer = p.el("n").expect("composer drawn");
	let (held, paste) = hold(&mut p);
	let held = held.expect("a menu");
	assert!(!paste, "a hold that lists the agents is no Paste");
	assert_eq!(held.from, Some(composer), "it rises out of the composer");
	assert_eq!(listed(&held), ["a", "c", "b", "d"], "running ones first");
	assert_eq!(held.node, "tray", "All agents… opens the hub through the tray");
	assert!(held.acts.iter().any(|a| a == "agents.open"));
}

#[test]
fn the_hold_lists_six_agents_and_leaves_the_rest_to_the_hub() {
	let ids = ["x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8"];
	let agents: Vec<(&str, &str)> = ids.iter().map(|id| (*id, "done")).collect();
	let mut p = phone(vec![tray(&agents)]);
	let held = hold(&mut p).0.expect("a menu");
	assert_eq!(listed(&held), ids[..6]);
	assert!(held.acts.iter().any(|a| a == "agents.open"));
}

#[test]
fn all_agents_opens_omps_hub_through_its_tray() {
	let mut p = phone(vec![tray(&[("a", "running")])]);
	p.view.take();
	assert!(p.view.open_hub(&mut p.app.ui));
	p.sync();
	let opened = p.view.take().into_iter().any(|o| match o {
		Output::Event(e) => e["id"] == "tray" && e["act"] == "agents.open",
		_ => false,
	});
	assert!(opened);
}

#[test]
fn an_older_omps_tray_opens_no_hub_so_the_hold_lists_every_agent() {
	let ids = ["x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8"];
	let agents: Vec<(&str, &str)> = ids.iter().map(|id| (*id, "done")).collect();
	let mut p = phone(vec![old_tray(&agents)]);
	let held = hold(&mut p).0.expect("a menu");
	assert_eq!(listed(&held), ids);
	assert!(!held.acts.iter().any(|a| a == "agents.open"), "no All agents… that would do nothing");
}

#[test]
fn on_an_older_omps_tray_all_agents_raises_the_list_out_of_the_composer() {
	let mut p = phone(vec![old_tray(&[("a", "running"), ("b", "done")])]);
	let composer = p.el("n").expect("composer drawn");
	p.view.take();
	assert!(p.view.has_hub());
	assert!(p.view.open_hub(&mut p.app.ui));
	let menu = p.view.take().into_iter().find_map(|o| match o {
		Output::Menu { items, from, .. } => Some((items, from)),
		_ => None,
	});
	let (items, from) = menu.expect("the list, now");
	assert_eq!(from, Some(composer));
	let acts: Vec<&str> = items.iter().map(|i| i.act.as_str()).collect();
	assert!(acts.contains(&"agent:open:a") && acts.contains(&"agent:open:b"));
}

#[test]
fn on_an_older_omps_tray_kill_goes_through_the_agents_card() {
	let mut p = phone(vec![old_tray(&[("a", "running")])]);
	p.view.take();
	assert!(p.view.kill("a"));
	let killed = p.view.take().into_iter().any(|o| match o {
		Output::Event(e) => e["id"] == "tray" && e["act"] == "tray.kill" && e["value"] == "a",
		_ => false,
	});
	assert!(killed, "omp's tray kills the agent its value names");
}

#[test]
fn on_a_tray_host_without_agents_there_is_no_way_in_and_the_hold_asks_for_paste() {
	let mut p = phone(vec![tray(&[])]);
	assert!(!p.view.has_hub());
	let (held, paste) = hold(&mut p);
	assert!(held.is_none());
	assert!(paste);
}

#[test]
fn with_omps_pill_the_hold_opens_the_hub_on_its_agents_segment() {
	let mut p = phone(vec![pill()]);
	let held = hold(&mut p).0.expect("a menu");
	assert_eq!(held.node, "seg");
	assert!(held.acts.iter().any(|a| a == "agents.open"));
}

#[test]
fn without_agents_the_hold_asks_for_paste() {
	let mut p = phone(Vec::new());
	let (held, paste) = hold(&mut p);
	assert!(held.is_none());
	assert!(paste);
}

/// A phone pane whose composer has everything omp puts in it.
fn full(text: &str) -> Pane {
	let mut p = Pane::new();
	p.phone = true;
	p.run = true;
	let root = p.app.ui.root();
	p.app.ui.add_class(root, "tn-phone");
	fill(&mut p, text);
	p
}

fn fill(p: &mut Pane, text: &str) {
	let click = |act: &str| json!({"click": act});
	p.frame(json!([
		["add", "main", "s1", null, {"id": "main", "k": "col"}],
		["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "n", "k": "col", "p": {"role": "omp.editor"}, "c": [
				{"id": "ctx", "k": "meter", "p": {"role": "omp.composer.context", "value": 0.6,
					"label": "60%", "total": "200K", "title": "Context 60% used\n120K of 200K tokens",
					"thresholds": {"warn": 0.5, "bad": 0.9}, "actions": click("status.context"),
					"marks": [{"at": 0.3, "title": "Compacts on send", "act": "compaction.cancel"}]}},
				{"id": "chips", "k": "row", "p": {"role": "omp.composer.chips", "hidden": true}},
				{"id": "line", "k": "row", "p": {"role": "omp.composer.line"}, "c": [
					{"id": "ed", "k": "editor", "p": {"text": text, "cursor": text.len(), "sendable": true}},
				]},
				{"id": "bar", "k": "row", "p": {"role": "omp.composer.bar"}, "c": [
					{"id": "model", "k": "row", "p": {"role": "omp.composer.model", "actions": click("status.model")}, "c": [
						{"id": "model.icon", "k": "icon", "p": {"name": "model"}},
						{"id": "model.name", "k": "text", "p": {"text": "Demo Model"}},
					]},
					{"id": "fx", "k": "row", "p": {"role": "omp.composer.effort", "actions": click("thinking.cycle")}, "c": [
						{"id": "fx.g", "k": "effort", "p": {"level": "high", "levels": ["off", "high"]}},
					]},
					{"id": "extras", "k": "status", "p": {"role": "omp.composer.extras"}, "c": [
						{"id": "plan", "k": "seg", "p": {"text": "Plan"}},
						{"id": "git", "k": "seg", "p": {"text": "main *1", "actions": click("status.git")}},
					]},
					{"id": "cost", "k": "text", "p": {"role": "omp.composer.usage", "text": "$0.24",
						"title": "Session cost $0.24", "actions": click("status.cost")}},
					{"id": "mic", "k": "row", "p": {"role": "omp.composer.dictation", "title": "Start dictation",
						"actions": click("dictation.toggle")}, "c": [{"id": "mic.i", "k": "icon", "p": {"name": "mic"}}]},
					{"id": "send", "k": "kbd", "p": {"role": "omp.composer.send", "keys": ["enter"],
						"title": "Send", "actions": click("submit")}},
				]},
			]},
		]}],
		["focus", "ed"],
	]));
	settle(p);
}

/// Syncs, and lets the fold land.
fn settle(p: &mut Pane) {
	p.sync();
	p.now += 800.0;
	p.app.ui.update(p.now);
	p.sync();
}

/// A turn starts: Stop in Send's place.
fn work(p: &mut Pane) {
	p.frame(json!([["del", "send"], ["add", "stop", "bar", null, {"id": "stop", "k": "text", "p": {
		"role": "omp.composer.stop", "text": "Stop", "title": "Stop", "actions": {"click": "interrupt"}}}]]));
	settle(p);
}

fn shows(p: &Pane, el: NodeId) -> bool {
	p.app.ui.node(el).layout().has_box
}

fn find(p: &Pane, selector: &str) -> Option<NodeId> {
	p.app
		.ui
		.query_all(selector)
		.expect("selector")
		.first()
		.copied()
}

fn attr(p: &Pane, el: NodeId, name: &str) -> Option<String> {
	Some(p.app.ui.attr(el, name)?.text()?.into_owned())
}

/// Taps `el`'s middle; the events that sent.
fn tap(p: &mut Pane, el: NodeId) -> Vec<Value> {
	p.events();
	let at = p.middle(el);
	p.tap_at(at);
	p.sync();
	p.events()
}

fn sent(events: &[Value], id: &str, act: &str) -> bool {
	events.iter().any(|e| e["id"] == id && e["act"] == act)
}

#[test]
fn send_waits_for_text_or_an_attachment() {
	let mut p = full("");
	let send = p.el("send").expect("send");
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("true"));
	let events = tap(&mut p, send);
	assert!(!sent(&events, "send", "submit"), "nothing to send: {events:?}");

	p.frame(json!([["set", "ed", {"text": "Fix it", "cursor": 6}]]));
	settle(&mut p);
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("false"));
	let events = tap(&mut p, send);
	assert!(sent(&events, "send", "submit"), "{events:?}");

	p.frame(json!([
		["set", "ed", {"text": "", "cursor": 0}],
		["add", "c1", "chips", null, {"id": "c1", "k": "text", "p": {"text": "notes.txt"}}],
		["set", "chips", {"hidden": null}],
	]));
	settle(&mut p);
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("false"), "an attachment is enough");
}

/// Outside the phone's layout Send takes a screen reader's press again.
#[test]
fn leaving_the_phones_layout_enables_send_again() {
	let mut p = full("");
	let send = p.el("send").expect("send");
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("true"));
	p.phone = false;
	settle(&mut p);
	assert_eq!(attr(&p, send, "aria-disabled"), None);
}

/// What an input method still composes is something to send: Send commits it
/// first, and takes Stop's place for it while a turn runs.
#[test]
fn a_composition_in_an_empty_draft_can_be_sent() {
	let kana = stencil_ui::input::Preedit { text: "にほん".into(), cursor: None };
	let mut p = full("");
	let send = p.el("send").expect("send");
	p.view.compose(&mut p.app.ui, Some(&kana));
	settle(&mut p);
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("false"));
	let events = tap(&mut p, send);
	assert!(sent(&events, "send", "submit"), "{events:?}");
	p.view.compose(&mut p.app.ui, None);
	settle(&mut p);
	assert_eq!(attr(&p, send, "aria-disabled").as_deref(), Some("true"), "cancelled: blank again");

	work(&mut p);
	p.view.compose(&mut p.app.ui, Some(&kana));
	settle(&mut p);
	assert!(!shows(&p, p.el("stop").expect("stop")), "a tap there would interrupt the turn");
	let send = find(&p, ".sf-send").expect("Send");
	let events = tap(&mut p, send);
	assert!(sent(&events, "n", "submit"), "{events:?}");
}

/// Tern 1.0.3's ACP chats name their composer's part and take no `submit` on
/// it: a Send there would do nothing, in the place of the button that stops
/// the turn.
#[test]
fn stop_stays_while_the_program_takes_no_send_in_its_place() {
	let mut p = full("Then test");
	p.frame(json!([["set", "n", {"composerPart": "composer"}]]));
	work(&mut p);
	let stop = p.el("stop").expect("stop");
	assert!(shows(&p, stop) && find(&p, ".sf-send").is_none());
	let events = tap(&mut p, stop);
	assert!(sent(&events, "stop", "interrupt"), "{events:?}");

	p.frame(json!([["set", "n", {"steer": true}]]));
	settle(&mut p);
	assert!(!shows(&p, stop), "one button in the slot");
	let send = find(&p, ".sf-send").expect("Send");
	let events = tap(&mut p, send);
	assert!(sent(&events, "n", "submit"), "{events:?}");
}

/// A program may keep both buttons and show the one of the moment: only a
/// Stop that shows gives its place to Send.
#[test]
fn a_hidden_stop_gives_its_place_to_no_second_send() {
	let mut p = full("Then test");
	p.frame(json!([["add", "stop", "bar", null, {"id": "stop", "k": "text", "p": {
		"role": "omp.composer.stop", "text": "Stop", "hidden": true,
		"actions": {"click": "interrupt"}}}]]));
	settle(&mut p);
	for _ in 0..2 {
		assert!(find(&p, ".sf-send").is_none(), "idle: the program's own Send");
		let send = p.el("send").expect("send");
		let events = tap(&mut p, send);
		assert!(sent(&events, "send", "submit") && !sent(&events, "n", "submit"), "{events:?}");

		p.frame(json!([["set", "stop", {"hidden": null}], ["set", "send", {"hidden": true}]]));
		settle(&mut p);
		assert!(find(&p, ".sf-send").is_some() && !shows(&p, p.el("stop").expect("stop")));
		p.frame(json!([["set", "stop", {"hidden": true}], ["set", "send", {"hidden": null}]]));
		settle(&mut p);
	}
}

/// Text the editor keeps until its program reads input goes ahead of the
/// Send that is to send it.
#[test]
fn a_steering_send_goes_after_the_text_its_editor_kept() {
	let mut p = full("");
	work(&mut p);
	p.frame(json!([["set", "ed", {"typeahead": true}]]));
	settle(&mut p);
	assert!(
		p.view
			.edit(&mut p.app.ui, EditOp::Insert("and test"))
			.is_some()
	);
	settle(&mut p);
	p.view.take();
	let send = find(&p, ".sf-send").expect("the kept text can be sent");
	let at = p.middle(send);
	p.tap_at(at);
	p.sync();
	let out = p.view.take();
	let typed = out
		.iter()
		.position(|o| matches!(o, Output::Typed(text) if text == "and test"));
	let submit = out
		.iter()
		.position(|o| matches!(o, Output::Event(e) if e["id"] == "n" && e["act"] == "submit"));
	assert!(typed.is_some() && typed < submit, "{typed:?} {submit:?}");
}

/// A new session has no usage to show until its agent reports some.
#[test]
fn the_models_icon_is_back_once_the_context_is_unknown() {
	let mut p = full("one");
	let icon = p.el("model.icon").expect("icon");
	assert!(find(&p, ".sf-ctx").is_some() && !shows(&p, icon), "the ring in its place");
	p.frame(json!([["del", "ctx"]]));
	settle(&mut p);
	assert!(find(&p, ".sf-ctx").is_none() && shows(&p, icon));
}

#[test]
fn a_running_turn_shows_stop_until_there_is_something_to_send() {
	let mut p = full("");
	work(&mut p);
	let stop = p.el("stop").expect("stop");
	assert!(shows(&p, stop) && find(&p, ".sf-send").is_none());
	let events = tap(&mut p, stop);
	assert!(sent(&events, "stop", "interrupt"), "{events:?}");

	p.frame(json!([["set", "ed", {"text": "Then test", "cursor": 9}]]));
	settle(&mut p);
	let send = find(&p, ".sf-send").expect("Send");
	assert!(!shows(&p, stop), "one button in the slot");
	assert!(attr(&p, send, "aria-label").is_some_and(|l| !l.is_empty()));
	let events = tap(&mut p, send);
	assert!(sent(&events, "n", "submit"), "it steers the turn: {events:?}");

	p.frame(json!([["set", "ed", {"text": "", "cursor": 0}]]));
	settle(&mut p);
	let stop = p.el("stop").expect("stop");
	assert!(shows(&p, stop) && find(&p, ".sf-send").is_none(), "sent: Stop again");
}

#[test]
fn the_box_is_one_row_until_somebody_types_then_grows_with_the_draft() {
	let mut p = full("one");
	let (col, model) = (p.el("n").expect("composer"), p.el("model").expect("model"));
	let height = |p: &mut Pane| p.app.ui.rect(col).raw().h;
	let one = height(&mut p);
	assert!(shows(&p, model));
	p.frame(json!([["set", "ed", {"text": "one\ntwo\nthree", "cursor": 13}]]));
	settle(&mut p);
	assert!(height(&mut p) > one + 30.0, "two more lines");
	p.focused = false;
	settle(&mut p);
	assert!(height(&mut p) < one, "folded, the row alone");
	assert!(!shows(&p, model));
	for button in [find(&p, ".sf-attach"), p.el("mic"), p.el("send")] {
		let r = p.app.ui.rect(button.expect("a button")).raw();
		assert!(r.w >= 40.0 && r.h >= 40.0, "a finger's target: {r:?}");
	}
}

/// Whether taps 21.5px from `el`'s middle, on each side, land on it.
fn takes_44px(p: &mut Pane, el: NodeId) -> bool {
	let at = p.middle(el);
	[(-21.5, 0.0), (21.5, 0.0), (0.0, -21.5), (0.0, 21.5)]
		.into_iter()
		.all(|(x, y)| {
			p.app
				.ui
				.hit_test(at.x + x, at.y + y)
				.is_some_and(|hit| p.app.ui.inclusive_ancestors(hit).any(|n| n == el))
		})
}

#[test]
fn the_rows_buttons_take_a_finger_44px_wide_and_tall() {
	let mut p = full("one");
	for folded in [false, true] {
		p.focused = !folded;
		settle(&mut p);
		for (name, el) in [("+", find(&p, ".sf-attach")), ("Send", p.el("send"))] {
			assert!(takes_44px(&mut p, el.expect(name)), "{name}, folded: {folded}");
		}
	}
	p.focused = true;
	work(&mut p);
	let steer = find(&p, ".sf-send").expect("Send in Stop's place");
	assert!(takes_44px(&mut p, steer));
	p.frame(json!([["set", "ed", {"text": "", "cursor": 0}]]));
	settle(&mut p);
	let stop = p.el("stop").expect("Stop");
	assert!(takes_44px(&mut p, stop));
}

/// A program that names its composer's parts, with none of omp's roles, has
/// the phone's row too: what + lists is not in the row as well.
#[test]
fn a_composer_without_omps_roles_has_the_phones_row() {
	let mut p = Pane::new();
	p.phone = true;
	let root = p.app.ui.root();
	p.app.ui.add_class(root, "tn-phone");
	p.frame(json!([
		["add", "main", "s1", null, {"id": "main", "k": "col"}],
		["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "n", "k": "col", "p": {"composerPart": "composer"}, "c": [
				{"id": "line", "k": "row", "p": {"composerPart": "fold-row"}, "c": [
					{"id": "ed", "k": "editor", "p": {"text": "one", "cursor": 3}},
				]},
				{"id": "bar", "k": "row", "p": {"composerPart": "bar"}, "c": [
					{"id": "model", "k": "text", "p": {"composerPart": "model", "text": "Demo Model"}},
					{"id": "extras", "k": "status", "p": {"composerPart": "extras"}, "c": [
						{"id": "plan", "k": "seg", "p": {"text": "Plan"}},
					]},
					{"id": "cost", "k": "text", "p": {"composerPart": "usage", "text": "$0.24"}},
				]},
			]},
		]}],
		["focus", "ed"],
	]));
	settle(&mut p);
	let labels: Vec<String> = menu(&p).rows.into_iter().map(|r| r.label).collect();
	assert_eq!(labels, ["Plan", "$0.24"]);
	for id in ["extras", "cost"] {
		assert!(!shows(&p, p.el(id).expect(id)), "{id} is behind +");
	}
	let plus = find(&p, ".sf-attach").expect("+");
	assert!(takes_44px(&mut p, plus));
	let (col, model) = (p.el("n").expect("composer"), p.el("model").expect("model"));
	let open = p.app.ui.rect(col).raw().h;
	assert!(shows(&p, model));
	p.focused = false;
	settle(&mut p);
	assert!(p.app.ui.rect(col).raw().h < open && !shows(&p, model), "folded, the row alone");
}

#[test]
fn the_models_button_carries_how_full_the_context_is() {
	let mut p = full("one");
	let ring = find(&p, ".sf-ctx").expect("the ring");
	let model = p.el("model").expect("model");
	assert_eq!(p.app.ui.parent(ring), Some(model));
	assert_eq!(attr(&p, ring, "data-level").as_deref(), Some("warn"));
	assert_eq!(attr(&p, ring, "aria-label").as_deref(), Some("Context 60% used"));
	assert!(!shows(&p, p.el("ctx").expect("meter")), "one marker for it");
	let events = tap(&mut p, model);
	assert!(sent(&events, "model", "status.model"), "{events:?}");
	p.frame(json!([["set", "ctx", {"value": 0.95}]]));
	p.sync();
	assert_eq!(attr(&p, ring, "data-level").as_deref(), Some("bad"));
	for (at, level) in [(0.5, "warn"), (0.9, "bad")] {
		p.frame(json!([["set", "ctx", {"value": at}]]));
		p.sync();
		let meter = p.el("ctx").expect("meter");
		assert_eq!(attr(&p, meter, "data-level").as_deref(), Some(level));
		assert_eq!(attr(&p, ring, "data-level").as_deref(), Some(level), "at {at}, as the meter");
	}
}

#[test]
fn the_microphone_shows_only_where_the_program_records_here() {
	let mut p = full("");
	let mic = p.el("mic").expect("mic");
	assert!(shows(&p, mic));
	p.run = false;
	settle(&mut p);
	assert!(!shows(&p, mic), "another machine's microphone is not this one's");
	p.frame(json!([["set", "mic", {"tone": "error"}]]));
	settle(&mut p);
	assert!(shows(&p, mic), "one that records can be stopped");
}

/// omp takes no Send until what was said is in the draft: its Send then has
/// no click, and a button there would ignore the tap.
#[test]
fn send_leaves_the_row_while_dictation_holds_the_draft() {
	let mut p = full("Fix it");
	p.run = false;
	p.frame(json!([
		["set", "ed", {"sendable": false}],
		["set", "mic", {"tone": "error", "title": "Stop recording and transcribe"}],
		["set", "send", {"tone": "muted", "title": "Finish dictation before sending", "actions": null}],
	]));
	for focused in [true, false] {
		p.focused = focused;
		settle(&mut p);
		assert!(!shows(&p, p.el("send").expect("send")), "focused: {focused}");
		assert!(shows(&p, p.el("mic").expect("mic")), "focused: {focused}");
	}

	p.focused = true;
	p.frame(json!([
		["set", "ed", {"sendable": true}],
		["set", "mic", {"tone": null}],
		["set", "send", {"tone": null, "title": "Send", "actions": {"click": "submit"}}],
	]));
	settle(&mut p);
	let send = p.el("send").expect("send");
	let events = tap(&mut p, send);
	assert!(sent(&events, "send", "submit"), "{events:?}");
}

/// omp's question stands in the composer's place, not on its glass: the
/// transcript behind it is not seen through it.
#[test]
fn a_question_and_its_parked_bar_keep_an_opaque_face() {
	for role in ["omp.editor.ask", "omp.editor.ask.hidden", "omp.editor.ask.approval"] {
		let mut p = full("");
		let style = |p: &Pane, id: &str, property: Property| {
			let el = p.el(id).expect("drawn");
			p.app.ui.node(el).style().computed.get(property).clone()
		};
		let none = style(&p, "bar", Property::BackdropFilter);
		assert_ne!(style(&p, "n", Property::BackdropFilter), none, "the composer is glass");
		let ring = style(&p, "n", Property::BoxShadow);

		p.frame(json!([["del", "n"], ["add", "ask", "dock", null, {"id": "ask", "k": "col",
		"p": {"role": role}, "c": [
			{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Which one?"}},
			{"id": "acts", "k": "row", "p": {"role": "omp.actions"}},
		]}]]));
		settle(&mut p);
		assert_eq!(style(&p, "ask", Property::BackdropFilter), none, "{role}");
		assert_ne!(style(&p, "ask", Property::BoxShadow), ring, "{role}: its own edge");
	}
}

fn menu(p: &Pane) -> ComposerMenu {
	let surface = p.screen.surfaces().live().expect("live");
	p.view.composer_menu(surface).expect("a composer")
}

fn run_row(p: &mut Pane, act: &ComposerAct) -> bool {
	let surface = p.screen.surfaces().live().expect("live");
	p.view.run_composer_row(surface, act)
}

/// What the program hides is not listed, alone or within what holds it, and a
/// row listed before does nothing once it is.
#[test]
fn plus_leaves_out_what_the_program_hides() {
	let mut p = full("");
	let before = menu(&p);
	let git = before.git.and_then(|row| row.act).expect("git acts");
	p.frame(json!([
		["set", "plan", {"hidden": true}],
		["set", "cost", {"hidden": true}],
		["set", "ctx", {"hidden": true}],
		["set", "fx", {"hidden": true}],
	]));
	settle(&mut p);
	let some = menu(&p);
	assert!(some.rows.is_empty() && some.effort.is_none(), "{:?}", some.rows);
	assert!(some.git.is_some());
	p.frame(json!([["set", "extras", {"hidden": true}]]));
	settle(&mut p);
	assert!(menu(&p).git.is_none(), "hidden with its strip");
	p.events();
	assert!(!run_row(&mut p, &git));
	p.sync();
	assert!(p.events().is_empty());
}

/// A mode drawn as a button acts from + only while the button itself would.
#[test]
fn a_disabled_or_busy_button_does_nothing_from_plus() {
	let mut p = full("");
	p.frame(json!([["add", "mode", "bar", null, {"id": "mode", "k": "button", "p": {
		"role": "omp.composer.mode", "text": "Fast", "actions": {"click": "mode.fast"}}}]]));
	settle(&mut p);
	let row = |p: &Pane| {
		menu(p)
			.rows
			.into_iter()
			.find(|r| r.label == "Fast")
			.expect("the mode")
	};
	let act = row(&p).act.expect("acts");
	for state in ["disabled", "busy"] {
		p.frame(json!([["set", "mode", {state: true}]]));
		settle(&mut p);
		assert_eq!(row(&p).act, None, "{state}");
		p.events();
		assert!(!run_row(&mut p, &act), "{state} since it was listed");
		p.sync();
		assert!(p.events().is_empty(), "{state}");
		p.frame(json!([["set", "mode", {state: null}]]));
		settle(&mut p);
	}
	assert!(run_row(&mut p, &act));
	p.sync();
	assert!(sent(&p.events(), "mode", "mode.fast"));
}

#[test]
fn plus_lists_what_the_row_has_no_room_for() {
	let mut p = full("");
	let surface = p.screen.surfaces().live().expect("live");
	let menu = p.view.composer_menu(surface).expect("a composer");
	let labels: Vec<&str> = menu.rows.iter().map(|r| r.label.as_str()).collect();
	assert_eq!(labels, ["Context", "Compacts on send", "Plan", "Session cost $0.24"]);
	assert_eq!(menu.rows[0].value, "60% / 200K");
	assert_eq!(menu.git.as_ref().map(|r| r.label.as_str()), Some("main *1"));
	let effort = menu.effort.expect("a level");
	assert_eq!(effort.level, "high");
	let (level, off) = &effort.levels[0];
	assert_eq!((level.as_str(), effort.levels.len()), ("off", 2));
	p.events();
	assert!(run_row(&mut p, off));
	assert!(run_row(&mut p, menu.rows[1].act.as_ref().expect("cancels")));
	p.sync();
	assert_eq!(p.events(), [
		json!({"ev": "action", "id": "fx", "act": "thinking.set", "value": "off", "sf": "s1"}),
		json!({"ev": "action", "id": "ctx", "act": "compaction.cancel", "sf": "s1"}),
	]);
}

/// An ACP agent's spending has a title without the amount.
#[test]
fn plus_shows_the_amount_beside_a_title_that_leaves_it_out() {
	let mut p = full("");
	p.frame(json!([["set", "cost", {"title": "Session cost"}]]));
	settle(&mut p);
	let surface = p.screen.surfaces().live().expect("live");
	let menu = p.view.composer_menu(surface).expect("a composer");
	let cost = menu.rows.last().expect("the spending");
	assert_eq!((cost.label.as_str(), cost.value.as_str()), ("Session cost", "$0.24"));
}

#[test]
fn every_chat_style_has_the_phones_one_composer_and_a_desktop_none_of_it() {
	for chat in [Chat::Reader, Chat::Spine, Chat::Console] {
		let mut p = full("one");
		p.chat = chat;
		settle(&mut p);
		assert_eq!(
			p.app
				.ui
				.query_all(".sf-dock.sf-chat-reader")
				.expect("selector")
				.len(),
			1
		);

		let mut desk = Pane::new();
		desk.chat = chat;
		fill(&mut desk, "one");
		work(&mut desk);
		assert!(find(&desk, ".sf-ctx, .sf-send, .sf-blank, .sf-steers").is_none());
		let docks = desk
			.app
			.ui
			.query_all(".sf-dock.sf-chat-reader")
			.expect("selector");
		assert_eq!(docks.len(), usize::from(chat == Chat::Reader), "its own style's dock");
	}
}
