//! What a phone user agrees to stays readable whole: a question's text over
//! its answers, and a command up for approval over its buttons.

use serde_json::{Value, json};
use stencil_math::Vec2;
use stencil_ui::{
	EditCommand, InputEvent, Key, NodeId, TextPos,
	css::{self, Property},
	input::selection_text,
};
use tern_surface::Chat;

use crate::support::Pane;

/// How much of a list fades at its lower edge while more follows, px.
const FADE: f32 = 32.0;

impl Pane {
	/// A phone pane `width`×`height`.
	fn consent(width: f32, height: f32) -> Self {
		let mut pane = Self::new();
		pane.phone = true;
		let root = pane.app.ui.root();
		pane.app.ui.add_class(root, "tn-phone");
		pane.app.ui.set_viewport(width, height, 1.0);
		pane.frame(json!([
			["add", "main", "s1", null, {"id": "main", "k": "col"}],
			["add", "layer", "s1", null, {"id": "layer", "k": "col"}]
		]));
		pane.sync();
		pane
	}

	/// Asks `title` and `subtitle` over Yes and No in a sheet without a
	/// search.
	fn question(&mut self, title: &str, subtitle: &str) {
		// The host lays the layer over the pane while something is in it.
		let ui = &mut self.app.ui;
		let layer = ui.children(ui.body())[2];
		ui.set_style(layer, "position:absolute;left:0;top:0;width:100vw;height:100vh".to_owned());
		self.frame(json!([["add", "q", "layer", null, {"id": "q", "k": "picker", "p": {
			"title": title, "subtitle": subtitle, "noun": "options", "size": "md",
			"layout": "rows", "preview": "none", "selected": "0",
			"items": [{"id": "0", "label": "Yes"}, {"id": "1", "label": "No"}],
			"actions": [
				{"id": "confirm", "label": "Select", "keys": ["enter"], "primary": true},
				{"id": "close", "label": "Close", "keys": ["esc"], "end": true}
			]
		}}]]));
		self.sync();
		self.sync();
		self.pass(1000.0);
	}

	/// The one element matching `selector`.
	fn only(&self, selector: &str) -> NodeId {
		let found = self.app.ui.query_all(selector).expect("a selector");
		assert_eq!(found.len(), 1, "{selector}");
		found[0]
	}

	/// Whether every character under `el` is drawn inside its box: none cut
	/// by an ellipsis, clipped or scrolled away.
	fn whole(&self, el: NodeId) -> bool {
		let ui = &self.app.ui;
		let room = ui.rect_now(el).raw();
		let (mut stack, mut seen) = (vec![el], String::new());
		while let Some(n) = stack.pop() {
			stack.extend(ui.children(n).iter().rev().copied());
			if !ui.node(n).is_text() {
				continue;
			}
			let text = ui.text_content(n);
			let ends = (TextPos::new(ui, n, 0), TextPos::new(ui, n, text.len()));
			for (_, range, r) in ui.char_rects(ends.0, ends.1) {
				if r.x >= room.x - 1.0
					&& r.x + r.w <= room.x + room.w + 1.0
					&& r.y >= room.y - 1.0
					&& r.y + r.h <= room.y + room.h + 1.0
				{
					seen.push_str(&text[range]);
				}
			}
		}
		let ink = |s: &str| s.split_whitespace().collect::<String>();
		ink(&seen) == ink(&ui.text_content(el))
	}

	/// Asserts both answers and Select lie on a pane `height` tall.
	fn answers_in_reach(&self, height: f32) {
		let ui = &self.app.ui;
		let mut seen = ui.query_all(".pk-row[data-pk='row']").expect("a selector");
		assert_eq!(seen.len(), 2, "Yes and No");
		seen.push(self.only(".pk-btn.primary"));
		let head = ui.rect_now(self.only(".pk-head")).raw();
		for el in seen {
			let r = ui.rect_now(el).raw();
			assert!(r.y >= head.y + head.h - 0.5, "under the question");
			assert!(r.y + r.h <= height, "on the pane");
		}
	}
}

#[test]
fn a_question_shows_whole_over_its_answers() {
	let mut pane = Pane::consent(320.0, 568.0);
	pane.question(
		"Your agent is asking to speak to a tool's manager.",
		"Put the call through to the devs? Tool name and the complaint, nothing personal.",
	);
	for part in [".pk-title", ".pk-title .t", ".pk-title .sub"] {
		assert!(pane.whole(pane.only(part)), "{part} is cut");
	}
	pane.answers_in_reach(568.0);
}

#[test]
fn a_long_question_scrolls_under_a_finger_to_its_end() {
	let mut pane = Pane::consent(320.0, 568.0);
	let lines: Vec<String> = (0..40).map(|i| format!("rm -rf /srv/part-{i}")).collect();
	pane.question("Allow tool: bash", &lines.join("\n"));
	pane.answers_in_reach(568.0);
	let title = pane.only(".pk-title");
	assert!(!pane.whole(title), "longer than its room");
	let at = pane.middle(title);
	for _ in 0..40 {
		pane.touch_down(at);
		pane.drag_to(Vec2::new(at.x, at.y - 40.0));
		pane.drag_to(Vec2::new(at.x, at.y - 90.0));
		pane.lift(Vec2::new(at.x, at.y - 90.0));
		pane.pass(1000.0);
	}
	let ui = &pane.app.ui;
	let (view, text) = (ui.rect_now(title).raw(), ui.rect_now(pane.only(".pk-title .sub")).raw());
	assert!(text.y + text.h <= view.y + view.h + 1.0, "its last line is in view");
	// Back down over it: the finger reads what went by, the sheet stays.
	let (sheet, head) = (pane.only(".pk-sheet"), pane.only(".pk-title .t"));
	let (stood, above) = (pane.app.ui.rect_now(sheet).raw(), pane.app.ui.rect_now(head).raw());
	pane.touch_down(at);
	for by in [40.0, 90.0, 160.0] {
		pane.drag_to(Vec2::new(at.x, at.y + by));
		pane.pass(16.0);
		assert_eq!(pane.app.ui.rect_now(sheet).raw().y, stood.y, "the sheet moved with the finger");
	}
	pane.lift(Vec2::new(at.x, at.y + 160.0));
	pane.pass(1000.0);
	assert!(pane.app.ui.rect_now(head).raw().y > above.y + 40.0, "it scrolled back");
	assert!(!pane.events().iter().any(|e| e["act"] == "close"), "the drag read, not dismissed");
}

#[test]
fn a_command_up_for_approval_shows_every_line_over_its_buttons() {
	let mut pane = Pane::consent(320.0, 568.0);
	let command = format!("echo {}\nrm -rf /srv/www", "a".repeat(400));
	for confirm in ["card", "strip", "scopes"] {
		let node: Value = json!({"id": "t", "k": "tool", "p": {
			"name": "bash", "title": "Bash", "target": command, "targetKind": "command",
			"status": "ask", "confirm": confirm, "ask": {}, "collapsible": true, "collapsed": true,
		}});
		pane.frame(json!([["add", "t", "main", null, node]]));
		pane.sync();
		let ui = &pane.app.ui;
		let target = pane.only(".sf-tool-target");
		assert!(pane.whole(target), "{confirm}: the command is cut");
		let shown = ui.rect_now(target).raw();
		let head = ui.rect_now(pane.only(".sf-tool-head")).raw();
		assert!(shown.x + shown.w <= 320.0 && shown.y + shown.h <= head.y + head.h);
		let buttons = ui.query_all(".sf-tool-ask-btn").expect("a selector");
		assert!(buttons.len() >= 2);
		for b in buttons {
			let r = ui.rect_now(b).raw();
			assert!(r.h >= 44.0 && r.y >= shown.y + shown.h, "{confirm}: a touch size, under it");
			assert!(r.x >= 0.0 && r.x + r.w <= 320.0, "{confirm}: on the pane");
		}
		pane.frame(json!([["del", "t"]]));
	}
}

/// A command that would read `exe.png` were its controls obeyed.
const REORDERED: &str = "# \u{202e}gnp.exe\u{202c}";

impl Pane {
	/// Where each character drawn under `el` lies: its text, left edge and
	/// width.
	fn drawn(&self, el: NodeId) -> Vec<(String, f32, f32)> {
		let ui = &self.app.ui;
		let (mut stack, mut out) = (vec![el], Vec::new());
		while let Some(n) = stack.pop() {
			stack.extend(ui.children(n).iter().rev().copied());
			if !ui.node(n).is_text() {
				continue;
			}
			let text = ui.text_content(n);
			let ends = (TextPos::new(ui, n, 0), TextPos::new(ui, n, text.len()));
			for (_, range, rect) in ui.char_rects(ends.0, ends.1) {
				out.push((text[range].to_owned(), rect.x, rect.w));
			}
		}
		out
	}

	/// Asserts [`REORDERED`] under `el` reads in the order it was sent, with
	/// room for a marker before `gnp.exe`.
	fn reads_as_sent(&self, el: NodeId) {
		let drawn = self.drawn(el);
		let at = |c: &str| {
			drawn
				.iter()
				.find(|d| d.0 == c)
				.expect("a drawn character")
				.1
		};
		assert!(at("g") < at("n") && at("n") < at("p") && at("p") < at("x"), "{drawn:?}");
		assert!(at("g") - at("#") > 40.0, "a marker stands before it: {drawn:?}");
	}
}

#[test]
fn a_command_with_direction_controls_reads_as_it_runs() {
	let mut pane = Pane::consent(393.0, 852.0);
	pane.frame(json!([["add", "t", "main", null, {"id": "t", "k": "tool", "p": {
		"name": "bash", "title": "Bash", "target": REORDERED, "targetKind": "command",
		"status": "ask", "ask": {},
	}}]]));
	pane.sync();
	let target = pane.only(".sf-tool-target");
	pane.reads_as_sent(target);
	assert_eq!(pane.app.ui.text_content(target), REORDERED, "the text itself is untouched");
	pane.events();
	let allow = pane.only(".sf-tool-ask-btn[data-variant='primary']");
	pane.click(allow);
	pane.sync();
	assert_eq!(pane.events(), [json!({"ev": "action", "id": "t", "act": "allow", "sf": "s1"})]);
}

#[test]
fn a_question_marks_what_hides_and_leaves_scripts_and_emoji_whole() {
	let mut pane = Pane::consent(393.0, 852.0);
	pane.question("שלום 👩\u{200d}💻", REORDERED);
	pane.reads_as_sent(pane.only(".pk-title .sub"));
	let title = pane.drawn(pane.only(".pk-title .t"));
	let at = |c: &str| {
		title
			.iter()
			.find(|d| d.0 == c)
			.expect("a drawn character")
			.1
	};
	assert!(at("ש") > at("ם"), "Hebrew reads right to left: {title:?}");
	let coder = title
		.iter()
		.find(|d| d.0.contains('👩'))
		.expect("the emoji");
	assert_eq!(coder.0, "👩\u{200d}💻", "one emoji");
	assert!(title.iter().all(|d| d.2 < 40.0), "and no marker: {title:?}");
}

/// A variation selector after an ideograph names another file. A question may
/// spell a name with one, but every command shows it, also in omp's approval
/// where the parts of the command have roles of their own.
#[test]
fn a_command_shows_the_variation_selectors_a_question_keeps() {
	/// A sheet that asks about a command, and its parts: whether each marks
	/// the selector.
	type Case<'a> = (&'a dyn Fn(&str) -> Value, &'a [(&'a str, bool)]);
	let (sent, plain) = ("rm -rf 葛\u{e0100}", "rm -rf 葛");
	let approval = |command: &str| {
		json!({"id": "ask", "k": "col", "p": {"role": "omp.approval"}, "c": [
			{"id": "term", "k": "col", "p": {"role": "omp.approval.term"}, "c": [
				{"id": "title", "k": "text", "p": {"role": "omp.approval.title", "text": command}},
				{"id": "code", "k": "list", "p": {"role": "omp.approval.code"}, "c": [
					{"id": "details", "k": "col", "p": {"role": "omp.approval.details"}, "c": [
						{"id": "cmd", "k": "text", "p": {"text": command}},
						{"id": "segment", "k": "text", "p": {
							"role": "omp.approval.segment", "text": command
						}}
					]}
				]}
			]}
		]})
	};
	let permission = |command: &str| {
		json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
			{"id": "body", "k": "col", "c": [
				{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": command}},
				{"id": "code", "k": "code", "p": {"text": command, "lang": "bash"}}
			]}
		]})
	};
	let tool = |command: &str| {
		json!({"id": "ask", "k": "tool", "p": {
			"name": "bash", "title": command, "target": command, "targetKind": "command",
			"status": "ask", "ask": {}
		}})
	};
	let sheets: [Case<'_>; 3] = [
		(&approval, &[
			("[data-id='cmd']", true),
			("[data-id='segment']", true),
			("[data-id='title']", false),
		]),
		(&permission, &[(".sf-code-body", true), ("[data-id='q']", false)]),
		(&tool, &[(".sf-tool-target", true), (".sf-tool-title", false)]),
	];
	for phone in [false, true] {
		for (sheet, parts) in &sheets {
			// How wide `part` draws `command`.
			let width = |command: &str, part: &str| {
				let mut pane = if phone {
					Pane::consent(852.0, 852.0)
				} else {
					Pane::new()
				};
				pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
					{"id": "dialog", "k": "col", "p": {"role": "omp.dock.dialog"}, "c": [sheet(command)]}
				]}]]));
				pane.sync();
				pane.sync();
				pane.pass(1000.0);
				let drawn = pane.drawn(pane.only(part));
				drawn.iter().map(|d| d.2).sum::<f32>()
			};
			for &(part, marks) in *parts {
				let more = width(sent, part) - width(plain, part);
				assert_eq!(more > 30.0, marks, "{part} is {more} wider, phone {phone}");
			}
		}
	}
}

#[test]
fn copying_a_marked_command_takes_the_command() {
	let mut pane = Pane::new();
	pane.main(&[json!({"id": "t", "k": "tool", "p": {
		"name": "bash", "title": "Bash", "target": REORDERED, "targetKind": "command",
		"status": "ask", "ask": {},
	}})]);
	let target = pane.only(".sf-tool-target");
	pane.reads_as_sent(target);
	let r = pane.app.ui.rect_now(target).raw();
	let y = r.y + r.h / 2.0;
	pane.press(Vec2::new(r.x + 0.5, y), 1);
	pane.move_to(Vec2::new(r.x + r.w - 0.5, y));
	pane.release(Vec2::new(r.x + r.w - 0.5, y));
	assert_eq!(selection_text(&pane.app.ui), REORDERED);
}

impl Pane {
	/// Asserts each of `selectors` is there, and that every match shows whole
	/// within a pane `width` wide.
	fn all_whole(&self, width: f32, selectors: &[&str]) {
		let ui = &self.app.ui;
		for selector in selectors {
			let found = ui.query_all(selector).expect("a selector");
			assert!(!found.is_empty(), "{selector}");
			for el in found {
				let text = ui.text_content(el);
				assert!(self.whole(el), "{selector} cuts {text:?}");
				let r = ui.rect_now(el).raw();
				assert!(r.x >= -0.5 && r.x + r.w <= width + 0.5, "{selector}: {text:?} runs out");
			}
		}
	}
}

/// An answer that says what it allows, far longer than a phone's line.
const LONG_ANSWER: &str =
	"Yes, and don't ask again for commands that start with `tar -czf - build/release | ssh deploy`";

#[test]
fn answers_that_say_what_they_allow_wrap_whole_at_the_largest_text_too() {
	for (width, font) in [(320.0, 13.0), (393.0, 13.0), (320.0, 20.0)] {
		let mut pane = Pane::consent(width, 568.0);
		pane.ui_font = font;
		let ui = &mut pane.app.ui;
		let layer = ui.children(ui.body())[2];
		ui.set_style(layer, "position:absolute;left:0;top:0;width:100vw;height:100vh".to_owned());
		pane.frame(json!([["add", "q", "layer", null, {"id": "q", "k": "picker", "p": {
			"title": "Allow?", "noun": "options", "size": "md",
			"layout": "rows", "preview": "none", "selected": "0",
			"items": [{"id": "0", "label": LONG_ANSWER, "detail": LONG_ANSWER}, {"id": "1", "label": "No"}],
			"actions": [{"id": "confirm", "label": "Select", "keys": ["enter"], "primary": true}]
		}}]]));
		pane.sync();
		pane.sync();
		pane.pass(1000.0);
		pane.all_whole(width, &[".pk-row .pk-label"]);
		let rows: Vec<_> = pane
			.app
			.ui
			.query_all(".pk-row[data-pk='row']")
			.expect("a selector")
			.into_iter()
			.map(|row| pane.app.ui.rect_now(row).raw())
			.collect();
		assert_eq!(rows.len(), 2);
		assert!(rows[1].y >= rows[0].y + rows[0].h - 0.5, "the rows do not overlap: {rows:?}");

		let mut pane = Pane::consent(width, 568.0);
		pane.ui_font = font;
		for confirm in ["card", "strip", "scopes"] {
			pane.frame(json!([["add", "t", "main", null, {"id": "t", "k": "tool", "p": {
				"name": "bash", "title": "Bash", "target": "ls", "targetKind": "command",
				"status": "ask", "confirm": confirm,
				"ask": {"text": LONG_ANSWER, "allow": LONG_ANSWER, "always": LONG_ANSWER,
					"scopes": [{"id": "once", "label": LONG_ANSWER}]},
			}}]]));
			pane.sync();
			pane.all_whole(width, &[".sf-tool-ask-text", ".sf-tool-ask-btn .sf-btn-label"]);
			if confirm == "scopes" {
				pane.all_whole(width, &[".sf-tool-scope .label"]);
			}
			pane.frame(json!([["del", "t"]]));
		}
	}
}

#[test]
fn a_tool_waiting_for_approval_wraps_its_name_and_every_fact_beside_it() {
	let long = "mcp__build_east_continuous_integration__delete_everything";
	for (width, font) in [(320.0, 13.0), (393.0, 13.0), (320.0, 20.0)] {
		let mut pane = Pane::consent(width, 568.0);
		pane.ui_font = font;
		for look in ["card", "strip", "scopes"] {
			for facts in [
				json!({}),
				json!({"target": "ls", "targetKind": "command"}),
				json!({"target": long, "targetKind": "path", "meta": [long, LONG_ANSWER],
					"badges": [{"text": long}, {"text": LONG_ANSWER, "tone": "info"}], "note": LONG_ANSWER}),
			] {
				let mut props = json!({"name": "mcp", "title": long, "status": "ask", "confirm": look});
				for (key, value) in facts.as_object().expect("an object") {
					props[key] = value.clone();
				}
				pane.frame(json!([["add", "t", "main", null, {"id": "t", "k": "tool", "p": props}]]));
				pane.sync();
				pane.all_whole(width, &[".sf-tool-title"]);
				if facts["target"].is_string() {
					pane.all_whole(width, &[".sf-tool-target"]);
				}
				if facts["note"].is_string() {
					pane.all_whole(width, &[
						".sf-tool-meta",
						".sf-tool-line > .sf-badge",
						".sf-tool-note",
					]);
				}
				pane.frame(json!([["del", "t"]]));
			}
		}
	}
}

#[test]
fn a_questionnaires_open_question_and_its_answers_wrap_whole() {
	let word = "build_east_continuous_integration_04_and_everything_under_it";
	let asked = format!("Remove every release older than a week from the build host now? {word}");
	for (width, font) in [(320.0, 13.0), (320.0, 20.0)] {
		for variant in ["list", "inline", "steps"] {
			let mut pane = Pane::consent(width, 568.0);
			pane.ui_font = font;
			pane.frame(json!([["add", "q", "main", null, {"id": "q", "k": "questions", "p": {
				"variant": variant, "submit": LONG_ANSWER, "hint": asked,
				"items": [{"id": "a", "prompt": asked, "description": asked, "required": true, "choices": [
					{"value": "y", "label": LONG_ANSWER, "detail": asked}, {"value": "n", "label": word}
				]}]
			}}]]));
			pane.sync();
			pane.all_whole(width, &[".q-prompt", ".q-desc", ".q-choice .q-label", ".q-choice"]);
			match variant {
				"inline" => pane.all_whole(width, &[".q-hint"]),
				_ => pane.all_whole(width, &[".q-foot .sf-button"]),
			}
			if variant == "steps" {
				pane.all_whole(width, &[".q-choice .q-detail"]);
			}
		}
	}
}

#[test]
fn a_permission_and_omps_approval_show_all_they_ask_and_allow() {
	let lines: Vec<String> = (0..60).map(|i| format!("rm -rf /srv/part-{i}")).collect();
	let command = lines.join("\n");
	let title = format!("mcp__{}__delete_everything", "build_east_continuous".repeat(4));
	for (width, font) in [(320.0, 13.0), (393.0, 13.0), (320.0, 20.0)] {
		for ask in [
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
				{"id": "body", "k": "col", "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": LONG_ANSWER}},
					{"id": "code", "k": "code", "p": {"text": command, "lang": "bash"}}
				]},
				{"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
					button("deny", "Deny"), button("always", LONG_ANSWER), button("once", "Allow")
				]}
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.approval"}, "c": [
				{"id": "term", "k": "col", "p": {"role": "omp.approval.term"}, "c": [
					{"id": "bar", "k": "row", "p": {"role": "omp.approval.bar"}, "c": [
						{"id": "title", "k": "text", "p": {
							"role": "omp.approval.title", "grow": 1, "truncate": "end", "text": title
						}}
					]},
					{"id": "code", "k": "list", "p": {"role": "omp.approval.code", "max": {"lines": 8}}, "c": [
						{"id": "details", "k": "col", "p": {"role": "omp.approval.details"}, "c": [
							{"id": "cmd", "k": "text", "p": {"text": command, "wrap": "word"}}
						]}
					]}
				]},
				{"id": "choices", "k": "list", "p": {"role": "omp.approval.choices"}, "c": [
					{"id": "grant", "k": "item", "p": {"role": "omp.approval.choice", "label": LONG_ANSWER}}
				]},
				{"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
					button("deny", "Deny"), button("approve", "Approve")
				]}
			]}),
		] {
			let mut pane = Pane::consent(width, 700.0);
			pane.ui_font = font;
			let approval = ask["p"]["role"] == "omp.approval";
			pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
				{"id": "composer", "k": "col", "c": [
					{"id": "dialog", "k": "col", "p": {"role": "omp.dock.dialog"}, "c": [ask]}
				]}
			]}]]));
			pane.sync();
			pane.sync();
			pane.pass(1000.0);
			pane.all_whole(width, &["[data-role='omp.btn'] > :is(.sf-text, .sf-btn-label)"]);
			let code = if approval {
				pane.all_whole(width, &["[data-role='omp.approval.title']", ".sf-item-label"]);
				".sf-list[data-role='omp.approval.code'] .sf-list-slot"
			} else {
				pane.all_whole(width, &["[data-role='omp.ask.question']"]);
				".sf-code-body"
			};
			let ui = &mut pane.app.ui;
			let mut at = ui.query_all(code).expect("a selector")[0];
			let command = at;
			let scroller = loop {
				at = ui.parent(at).expect("a box that scrolls the command");
				if ui.max_scroll(at)[1] > 100.0 {
					break at;
				}
			};
			assert!(
				ui.scroll_size(scroller).w <= ui.client_size(scroller).w + 0.5,
				"no line runs out"
			);
			let end = ui.max_scroll(scroller)[1];
			ui.set_scroll(scroller, 0.0, end);
			while let Some(outer) = ui.parent(at) {
				let end = ui.max_scroll(outer)[1];
				ui.set_scroll(outer, 0.0, end);
				at = outer;
			}
			pane.pass(100.0);
			let ui = &pane.app.ui;
			let (text, view) = (ui.rect_now(command).raw(), ui.rect_now(scroller).raw());
			let foot = ui.rect_now(pane.only("[data-role='omp.actions']")).raw();
			assert!(text.y + text.h <= view.y + view.h + 1.0, "its last line is in view");
			assert!(view.y + view.h <= foot.y + 1.0, "it ends over the answers");
			assert!(foot.y + foot.h <= 700.5, "which stay on the pane: {foot:?}");
			let dialog = pane.only("[data-role='omp.dock.dialog']");
			for part in ["[data-role='omp.approval.title']", ".sf-item"] {
				for el in ui.query_all(part).expect("a selector") {
					let mut up = ui.parent(el);
					let reach = std::iter::from_fn(|| {
						let at = up?;
						up = ui.parent(at);
						Some(at)
					});
					let hidden = reach.take_while(|&at| at != dialog).find(|&at| {
						ui.scroll_size(at).h > ui.client_size(at).h + 2.0 && ui.max_scroll(at)[1] < 1.0
					});
					assert!(hidden.is_none(), "{part} is cut by a box that does not scroll");
				}
			}
		}
	}
}

#[test]
fn an_ask_sheets_answers_wrap_whole_also_as_one_word() {
	let word = "build_east_continuous_integration_04_and_everything_under_it".repeat(2);
	let asked = "Remove every release older than a week from the build host?";
	for (width, font) in [(320.0, 13.0), (320.0, 20.0)] {
		for role in ["omp.editor.ask", "omp.overlay.ask"] {
			let mut pane = Pane::consent(width, 700.0);
			pane.ui_font = font;
			let mut ask = json!({"id": "ask", "k": "col", "p": {"role": role}, "c": [
				{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": asked}},
				{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": [
					{"id": "y", "k": "item", "p": {"role": "omp.ask.option", "label": word, "detail": word}},
					{"id": "m", "k": "item", "p": {"role": "omp.ask.option", "label": word, "detail": word,
						"value": "Recommended"}},
					{"id": "n", "k": "item", "p": {"role": "omp.ask.option", "label": "No"}}
				]}
			]});
			if role == "omp.overlay.ask" {
				ask = json!({"id": "dialog", "k": "col", "p": {"role": "omp.dock.dialog"}, "c": [ask]});
			}
			pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
				{"id": "composer", "k": "col", "c": [ask]}
			]}]]));
			pane.sync();
			pane.sync();
			pane.pass(1000.0);
			pane.all_whole(width, &[
				"[data-role='omp.ask.question']",
				".sf-item-label",
				".sf-item-detail",
				".sf-item-value",
			]);
		}
	}
}

/// A button of omp's action row.
fn button(id: &str, label: &str) -> Value {
	json!({"id": id, "k": "row", "p": {"role": "omp.btn"}, "c": [
		{"id": format!("{id}.label"), "k": "text", "p": {"text": label}}
	]})
}

/// The dock as tall as the pane lets it (termview's `.tv-dock`), under a top
/// bar.
const DOCK: &str = "position:absolute;left:0;right:0;bottom:0;display:flex;flex-direction:column;\
                    max-height:calc(100vh - 60px)";

impl Pane {
	/// Asks `sheet` in the dock's dialog over a composer.
	fn docked(&mut self, sheet: &Value) {
		let ui = &mut self.app.ui;
		let dock = ui.children(ui.body())[1];
		ui.set_style(dock, DOCK.to_owned());
		self.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "composer", "k": "col", "c": [
				{"id": "dialog", "k": "col", "p": {"role": "omp.dock.dialog"}, "c": [sheet]},
				{"id": "editor", "k": "col", "p": {"role": "omp.editor"}, "c": [
					{"id": "ed", "k": "editor", "p": {"text": "", "cursor": 0}}
				]}
			]}
		]}], ["focus", "input"]]));
		self.sync();
		self.sync();
		self.pass(1000.0);
	}

	/// Whether scroller `el` keeps the scrollbar that says it goes on.
	fn marked(&self, el: NodeId) -> bool {
		let ui = &self.app.ui;
		let style = &ui.node(el).style().computed;
		!style.is(Property::ScrollbarWidth, css::Keyword::None)
			&& style
				.px_opt(Property::StencilScrollbarShow, 0.0)
				.is_some_and(|least| ui.max_scroll(el)[1] > least)
	}

	/// The boxes around `el` up to the dock's dialog or the sheet's card,
	/// inside out.
	fn boxes(&self, el: NodeId) -> Vec<NodeId> {
		let ui = &self.app.ui;
		let dialog = self.only(":is([data-role='omp.dock.dialog'], .sf-ov-card)");
		let mut out: Vec<_> = ui
			.inclusive_ancestors(el)
			.take_while(|&n| n != dialog)
			.collect();
		out.push(dialog);
		out
	}

	/// Asserts that every character under `el` comes into sight inside the
	/// dialog, scrolling what a finger scrolls.
	fn reads_by_scrolling(&mut self, el: NodeId) {
		let boxes = self.boxes(el);
		let ui = &mut self.app.ui;
		let scrollers: Vec<_> = boxes
			.iter()
			.copied()
			.filter(|&n| ui.user_scrollable(n)[1])
			.collect();
		let sideways = boxes.iter().any(|&n| ui.user_scrollable(n)[0]);
		let width = ui.client_size(ui.root()).w;
		let mut texts = vec![el];
		let mut at = 0;
		while at < texts.len() {
			texts.extend(ui.children(texts[at]).iter().copied());
			at += 1;
		}
		texts.retain(|&n| ui.node(n).is_text());
		let mut unseen: Vec<(NodeId, usize)> = Vec::new();
		for &n in &texts {
			let text = ui.text_content(n);
			unseen.extend(
				text
					.char_indices()
					.filter(|c| !c.1.is_whitespace())
					.map(|c| (n, c.0)),
			);
		}
		assert!(!unseen.is_empty(), "it says something");
		// Each scroller by a quarter of its height, the inner ones fastest.
		let mut offsets = vec![0.0_f32; scrollers.len()];
		loop {
			for (&n, &y) in scrollers.iter().zip(&offsets) {
				ui.set_scroll(n, 0.0, y);
			}
			let view = boxes.iter().fold((0.0_f32, f32::MAX), |view, &n| {
				let r = ui.rect_now(n).raw();
				(view.0.max(r.y), view.1.min(r.y + r.h))
			});
			for &n in &texts {
				let len = ui.text_content(n).len();
				let ends = (TextPos::new(ui, n, 0), TextPos::new(ui, n, len));
				for (_, range, r) in ui.char_rects(ends.0, ends.1) {
					// Its middle: a face may be taller than its line. Sideways a
					// finger may have to scroll to it.
					let across = sideways || (r.x >= -0.5 && r.x + r.w <= width + 0.5);
					if across && r.y + r.h * 0.25 >= view.0 && r.y + r.h * 0.75 <= view.1 {
						unseen.retain(|&(of, at)| of != n || !range.contains(&at));
					}
				}
			}
			if unseen.is_empty() {
				break;
			}
			let Some(next) =
				(0..scrollers.len()).find(|&i| offsets[i] < ui.max_scroll(scrollers[i])[1])
			else {
				break;
			};
			offsets[..next].fill(0.0);
			let step = (ui.client_size(scrollers[next]).h / 4.0).max(4.0);
			offsets[next] = (offsets[next] + step).min(ui.max_scroll(scrollers[next])[1]);
		}
		for &n in &scrollers {
			ui.set_scroll(n, 0.0, 0.0);
		}
		let text = ui.text_content(el);
		assert!(unseen.is_empty(), "{} of {text:?} never show", unseen.len());
	}

	/// How much of `el` shows inside the dialog as it opens.
	fn shows(&self, el: NodeId) -> f32 {
		let ui = &self.app.ui;
		let view = self
			.boxes(el)
			.into_iter()
			.fold((0.0_f32, f32::MAX), |view, n| {
				let r = ui.rect_now(n).raw();
				(view.0.max(r.y), view.1.min(r.y + r.h))
			});
		view.1 - view.0
	}
}

#[test]
fn answers_naming_whole_commands_scroll_under_what_they_answer() {
	let command = "tar -czf - build/release | ssh deploy && ".repeat(10);
	let (always, once) = (format!("Always allow {command}"), format!("Allow {command}"));
	let answers = json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
		button("deny", "Deny"), button("always", &always), button("once", &once)
	]});
	let question = "[data-role='omp.ask.question']";
	let title = "[data-role='omp.approval.title']";
	let detail = "[data-role='omp.hook-select.detail']";
	for (ask, parts) in [
		(
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
				{"id": "body", "k": "col", "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Run this command?"}},
					{"id": "code", "k": "code", "p": {"text": command, "lang": "bash"}}
				]},
				answers
			]}),
			[question, ".sf-code-body"],
		),
		(
			json!({"id": "ask", "k": "col", "p": {"role": "omp.approval"}, "c": [
				{"id": "term", "k": "col", "p": {"role": "omp.approval.term"}, "c": [
					{"id": "bar", "k": "row", "p": {"role": "omp.approval.bar"}, "c": [
						{"id": "title", "k": "text", "p": {"role": "omp.approval.title", "text": "bash"}}
					]},
					{"id": "code", "k": "list", "p": {"role": "omp.approval.code", "max": {"lines": 8}}, "c": [
						{"id": "details", "k": "col", "p": {"role": "omp.approval.details"}, "c": [
							{"id": "cmd", "k": "text", "p": {"text": command, "wrap": "word"}}
						]}
					]}
				]},
				{"id": "choices", "k": "list", "p": {"role": "omp.approval.choices"}, "c": [
					{"id": "grant", "k": "item", "p": {"role": "omp.approval.choice", "label": always}}
				]},
				answers
			]}),
			[title, "[data-role='omp.approval.details']"],
		),
		(
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-confirm"}, "c": [
				{"id": "head", "k": "col", "p": {"role": "omp.hook-select.head"}, "c": [
					{"id": "title", "k": "text", "p": {
						"role": "omp.hook-select.title", "text": "Run this command?", "wrap": "word"
					}},
					{"id": "detail", "k": "text", "p": {
						"role": "omp.hook-select.detail", "text": command, "wrap": "word"
					}}
				]},
				answers
			]}),
			["[data-role='omp.hook-select.title']", detail],
		),
	] {
		for (width, font) in [(320.0, 13.0), (320.0, 20.0), (393.0, 13.0)] {
			let mut pane = Pane::consent(width, 568.0);
			pane.ui_font = font;
			pane.docked(&ask);
			let row = pane.only("[data-role='omp.actions']");
			let foot = pane.app.ui.rect_now(row).raw();
			assert!(
				foot.y >= 0.0 && foot.y + foot.h <= 568.5,
				"the answers are on the pane: {foot:?}"
			);
			assert!(
				pane.shows(row) >= foot.h - 1.0,
				"none cut off under the sheet: {foot:?}, {} shows",
				pane.shows(row)
			);
			for part in parts {
				let el = pane.only(part);
				assert!(pane.shows(el) >= 14.0, "{part} shows over the answers as it opens");
				pane.reads_by_scrolling(el);
			}
			for answer in pane
				.app
				.ui
				.query_all("[data-role='omp.btn']")
				.expect("a selector")
			{
				pane.reads_by_scrolling(answer);
			}
		}
	}
}

#[test]
fn a_long_prompt_scrolls_over_its_field_and_submit() {
	let lines: Vec<String> = (0..60).map(|i| format!("rm -rf /srv/part-{i}")).collect();
	let short = "Which host loses its releases?";
	let long = "Type the name of the host whose releases go, all of them, for good? ".repeat(8);
	for (width, height, font) in [
		(320.0, 568.0, 13.0),
		(320.0, 568.0, 20.0),
		(393.0, 852.0, 13.0),
		(390.0, 470.0, 13.0),
		(320.0, 315.0, 13.0),
		(320.0, 315.0, 20.0),
	] {
		for (title, detail) in [(short, lines.join("\n")), (long.as_str(), lines.join("\n"))] {
			let mut pane = Pane::consent(width, height);
			pane.ui_font = font;
			pane.docked(
				&json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-input"}, "c": [
					{"id": "head", "k": "col", "p": {"role": "omp.hook-input.head", "gap": "xs"}, "c": [
						{"id": "line", "k": "row", "p": {"gap": "md", "align": "baseline"}, "c": [
							{"id": "title", "k": "text", "p": {
								"role": "omp.hook-input.title", "text": title, "wrap": "word", "grow": 1
							}}
						]},
						{"id": "detail", "k": "text", "p": {
							"role": "omp.hook-input.detail", "text": detail, "wrap": "word"
						}}
					]},
					{"id": "field", "k": "col", "p": {"role": "omp.hook-input.field"}, "c": [
						{"id": "input", "k": "input", "p": {"text": "", "cursor": 0, "placeholder": "host"}}
					]},
					{"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
						button("acts/cancel", "Cancel"), button("acts/submit", "Submit")
					]}
				]}),
			);
			let submit = pane.only("[data-id$='/submit']");
			if height < 470.0 {
				// The keyboard leaves no room for all of it: it scrolls whole.
				pane.reads_by_scrolling(submit);
				for part in
					["[data-role='omp.hook-input.title']", "[data-role='omp.hook-input.detail']"]
				{
					let el = pane.only(part);
					pane.reads_by_scrolling(el);
				}
				continue;
			}
			let ui = &pane.app.ui;
			let cancel = pane.only("[data-id$='/cancel']");
			for part in ["[data-role='omp.hook-input.field'] .sf-input", "[data-id$='/submit']"] {
				let el = pane.only(part);
				let r = ui.rect_now(el).raw();
				assert!(r.h >= 43.0 && pane.shows(el) >= r.h - 1.0, "{part} is cut: {r:?}");
				assert!(r.y >= 0.0 && r.y + r.h <= height + 0.5, "{part} is off the pane: {r:?}");
			}
			// Cancel stands on the sheet itself, over the head.
			let (stop, sheet) = (
				ui.rect_now(cancel).raw(),
				ui.rect_now(pane.only("[data-role='omp.dock.dialog']"))
					.raw(),
			);
			assert!(stop.h >= 43.0 && stop.y >= sheet.y, "Cancel is cut: {stop:?} in {sheet:?}");
			// What scrolls passes under Cancel nowhere.
			let text = ui
				.rect_now(pane.only("[data-role='omp.hook-input.detail']"))
				.raw();
			assert!(title != short || font > 13.0 || text.h > height * 0.12, "room to read: {text:?}");
			let heading = pane.only("[data-role='omp.hook-input.title']");
			assert!(
				title != short
					|| font > 13.0
					|| pane.shows(heading) >= ui.rect_now(heading).raw().h - 1.0,
				"a short title shows whole"
			);
			let label = ui
				.rect_now(pane.only("[data-id$='/cancel'] > .sf-text"))
				.raw();
			assert!(text.y >= label.y + label.h, "{text:?} runs under {label:?}");
			for part in ["[data-role='omp.hook-input.title']", "[data-role='omp.hook-input.detail']"] {
				let el = pane.only(part);
				pane.reads_by_scrolling(el);
			}
		}
	}
}

/// Every sheet a program asks on a phone shows whole what it asks, what it
/// explains and what each answer says: at both widths, at larger text, as
/// sentences and as one long word. A new kind of question joins the table.
#[test]
fn every_sheet_that_asks_shows_all_it_asks_and_answers() {
	let word = "build_east_continuous_integration_04_and_everything_under_it";
	let sentence = "Delete every release older than a week from the build host and its backups";
	for (width, font) in [(320.0, 13.0), (390.0, 13.0), (320.0, 20.0)] {
		for text in [word, sentence] {
			let item = |id: usize| json!({"id": id.to_string(), "label": text, "detail": text});
			let picker = |more: Value| {
				let mut props = json!({
					"title": text, "subtitle": text, "noun": "options", "size": "md",
					"layout": "rows", "preview": "none", "selected": "0", "query": null,
					"items": (0..7).map(item).collect::<Vec<_>>(),
					"actions": [{"id": "confirm", "label": "Select", "keys": ["enter"], "primary": true}]
				});
				for (key, value) in more.as_object().expect("an object") {
					props[key] = value.clone();
				}
				json!({"id": "ask", "k": "picker", "p": props})
			};
			let line = |id: &str, role: &str| {
				json!({"id": id, "k": "text", "p": {
					"role": role, "text": text, "truncate": "middle", "lines": 1
				}})
			};
			let editor = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-editor"}, "c": [
				{"id": "head", "k": "col", "p": {"role": "omp.hook-editor.head"}, "c": [
					{"id": "t", "k": "text", "p": {"role": "omp.hook-editor.title", "text": text, "wrap": "word"}},
					{"id": "d", "k": "text", "p": {"role": "omp.hook-editor.detail", "wrap": "word",
						"text": vec![text; 40].join("\n")}}
				]},
				{"id": "field", "k": "col", "p": {"role": "omp.hook-editor.field"}, "c": [
					{"id": "input", "k": "editor", "p": {"text": "", "cursor": 0}}
				]},
				{"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
					button("acts/cancel", "Cancel"), button("acts/submit", "Submit")
				]}
			]});
			let rows: &[&str] =
				&[".pk-title .t", ".pk-title .sub", ".pk-row .pk-label", ".pk-row .pk-detail"];
			let answers = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
				{"id": "opts", "k": "list", "p": {"role": "omp.hook-select.options"}, "c": [
					{"id": "y", "k": "item", "p": {"label": text, "detail": text}}
				]}
			]});
			let form = |field: Value| json!({"id": "ask", "k": "overlay", "p": {"role": "omp.overlay.form", "head": "Form"}, "c": [field]});
			let cases: [(&str, &str, Value, &[&str]); 16] = [
				(
					"a command waiting outside the chat",
					"dock",
					json!({"id": "ask", "k": "tool", "p": {
						"name": "bash", "title": "Bash", "target": text, "targetKind": "command",
						"status": "ask", "ask": {}
					}}),
					&[".sf-tool-title", ".sf-tool-target"],
				),
				(
					"a code to compare",
					"layer",
					json!({"id": "ask", "k": "overlay", "p": {"role": "omp.overlay.login", "head": "Sign in"}, "c": [
						{"id": "code", "k": "row", "p": {"role": "omp.login.code", "align": "center"}, "c": [
							{"id": "v", "k": "text", "p": {"spans": [{"s": "mono", "t": "ABCDEFGH-IJKLMNOP"}]}}
						]}
					]}),
					&["[data-role='omp.login.code']"],
				),
				("answers that say what follows", "dock", answers, &[
					".sf-item-label",
					".sf-item-detail",
				]),
				(
					"a dropdown",
					"layer",
					form(json!({"id": "s", "k": "select", "p": {
						"label": text, "value": "a", "options": [{"value": "a", "label": text}]
					}})),
					&[".sf-select-label", ".sf-select-v"],
				),
				(
					"a long code",
					"layer",
					form(json!({"id": "s", "k": "otp", "p": {"length": 10, "text": "1234567890"}})),
					&[".sf-otp-cell"],
				),
				("a picker", "layer", picker(json!({})), rows),
				("a picker with a search", "layer", picker(json!({"query": "", "cursor": 0})), rows),
				(
					"an extension's search",
					"layer",
					picker(json!({"query": "", "cursor": 0, "noun": "results"})),
					rows,
				),
				(
					"a place to move to",
					"layer",
					json!({"id": "ask", "k": "overlay", "p": {"anchor": "bottom", "size": "lg", "modal": true}, "c": [
						{"id": "move", "k": "card", "p": {"role": "omp.dialog.move", "head": "Move"}, "c": [
							{"id": "l", "k": "list", "c": [
								{"id": "y", "k": "item", "p": {"label": text, "detail": text}}
							]},
							{"id": "b", "k": "button", "p": {"label": text}}
						]}
					]}),
					&[".sf-item-label", ".sf-item-detail", ".sf-button .sf-btn-label"],
				),
				("a picker of cards", "layer", picker(json!({"layout": "cards"})), rows),
				(
					"a delete in a list",
					"layer",
					picker(json!({"size": "lg", "confirm": {"text": text, "act": "delete"}})),
					&[".pk-confirm .pk-ct"],
				),
				("a prompt for text", "dialog", editor, &["[data-role='omp.hook-editor.title']"]),
				(
					"a page to open",
					"layer",
					json!({"id": "ask", "k": "overlay", "p": {"role": "omp.overlay.login", "head": format!("Sign in to {text}")}, "c": [
						line("url", "omp.login.url")
					]}),
					&[".pp-title", ".pp-sub", "[data-role='omp.login.url']"],
				),
				(
					"an alert",
					"layer",
					json!({"id": "ask", "k": "overlay", "p": {"role": "omp.overlay.alert", "head": text}, "c": [
						{"id": "b", "k": "text", "p": {"text": text}}
					]}),
					&[".sf-ov-title"],
				),
				(
					"a plugin's question",
					"layer",
					json!({"id": "ask", "k": "overlay", "p": {"role": "notes.confirm", "head": text, "foot": "foot"}, "c": [
						{"id": "foot", "k": "row", "c": [
							{"id": "b", "k": "button", "p": {"label": text}}
						]}
					]}),
					&[".sf-ov-title", ".sf-button .sf-btn-label"],
				),
				(
					"a card in the chat",
					"main",
					json!({"id": "ask", "k": "col", "p": {"role": "omp.ask.card"}, "c": [
						{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": [
							{"id": "y", "k": "item", "p": {"role": "omp.ask.option", "label": text, "detail": text}}
						]},
						line("sum", "omp.ask.summary")
					]}),
					&[".sf-item-label", ".sf-item-detail", "[data-role='omp.ask.summary']"],
				),
			];
			for (name, place, ask, parts) in cases {
				println!("{name} at {width}, text {font}: {text}");
				let mut pane = Pane::consent(width, 700.0);
				pane.ui_font = font;
				if matches!(place, "dialog" | "dock") {
					pane.docked(&ask);
				} else {
					let ui = &mut pane.app.ui;
					let layer = ui.children(ui.body())[2];
					let style = "position:absolute;left:0;top:0;width:100vw;height:100vh";
					ui.set_style(layer, style.to_owned());
					pane.frame(json!([["add", "ask", place, null, ask]]));
					pane.sync();
					pane.sync();
					pane.pass(1000.0);
				}
				pane.all_whole(width, parts);
				let ui = &pane.app.ui;
				for heading in ui.query_all(".pp-ht").expect("a selector") {
					let h = ui.rect_now(heading).raw();
					for action in ui
						.query_all(".pp-lead:not(.sf-hidden), .pp-trail:not(.sf-hidden)")
						.expect("a selector")
					{
						let a = ui.rect_now(action).raw();
						assert!(
							a.w == 0.0 || a.x + a.w <= h.x + 0.5 || h.x + h.w <= a.x + 0.5,
							"{name}: the head's title {h:?} runs under its action {a:?}"
						);
					}
				}
				if place == "dialog" {
					pane.reads_by_scrolling(pane.only("[data-role='omp.hook-editor.detail']"));
					let submit = pane.only("[data-id$='/submit']");
					assert!(pane.shows(submit) >= 43.0, "Submit is on the pane");
				}
			}
		}
	}
}

/// A list to choose from, which an icon names, keeps its one-line head beside
/// its search, whatever its rows are called; a question wraps over its search.
#[test]
fn a_searchable_list_that_asks_nothing_keeps_its_head_in_one_line() {
	let long = "of every provider this machine and its containers can sign in to";
	for (more, asks) in [
		(json!({"title": format!("Models {long}"), "noun": "models", "icon": "cpu"}), false),
		(json!({"title": format!("Theme {long}"), "noun": "themes", "icon": "ink"}), false),
		(json!({"title": format!("Delete which {long}?"), "noun": "models"}), true),
	] {
		let mut pane = Pane::consent(390.0, 700.0);
		let mut props = json!({
			"size": "md", "layout": "rows", "query": "", "items": [{"id": "0", "label": "One"}]
		});
		for (key, value) in more.as_object().expect("an object") {
			props[key] = value.clone();
		}
		pane.layered(&json!({"id": "ask", "k": "picker", "p": props}));
		let ui = &pane.app.ui;
		let title = ui.rect_now(pane.only(".pk-title .t")).raw();
		let search = ui.rect_now(pane.only(".pk-search")).raw();
		if asks {
			assert!(title.h > 40.0, "{more} wraps: {title:?}");
			assert!(search.y >= title.y + title.h, "{search:?} under {title:?}");
		} else {
			assert!(title.h < 30.0, "{more} is one line: {title:?}");
			assert!(search.x >= title.x + title.w, "{search:?} beside {title:?}");
			assert!(search.y < title.y + title.h && title.y < search.y + search.h, "on its line");
		}
	}
}

impl Pane {
	/// Shows `sheet` in a layer over the whole pane.
	fn layered(&mut self, sheet: &Value) {
		let ui = &mut self.app.ui;
		let layer = ui.children(ui.body())[2];
		ui.set_style(layer, "position:absolute;left:0;top:0;width:100vw;height:100vh".to_owned());
		self.frame(json!([["add", sheet["id"], "layer", null, sheet]]));
		self.sync();
		self.sync();
		self.pass(1000.0);
	}

	/// Sets `props` on node `id`, as the program answers.
	fn sets(&mut self, id: &str, props: Value) {
		self.frame(json!([["set", id, props]]));
		self.sync();
		self.pass(100.0);
	}

	/// Asserts `el` lies whole in the part of the picker's list that shows.
	fn in_list(&self, el: NodeId) {
		let ui = &self.app.ui;
		let (view, r) = (ui.rect_now(self.only(".pk-scroll")).raw(), ui.rect_now(el).raw());
		assert!(r.h > 0.0, "it is drawn");
		assert!(
			r.y >= view.y - 0.5 && r.y + r.h <= view.y + view.h + 0.5,
			"{r:?} is cut by the list {view:?}"
		);
	}

	/// Asserts `el` lies whole in the list, above the fade at its lower edge
	/// while more follows.
	fn unfaded(&self, el: NodeId) {
		self.in_list(el);
		let ui = &self.app.ui;
		let list = self.only(".pk-scroll");
		let (view, r) = (ui.rect_now(list).raw(), ui.rect_now(el).raw());
		let more = ui.max_scroll(list)[1] - ui.node(list).scroll[1] > 0.5;
		assert!(
			!more || r.y + r.h <= view.y + view.h - FADE + 0.5,
			"{r:?} runs into the fade of the list {view:?}"
		);
	}
}

/// A delete asked at the list's lower edge shows its question and both of its
/// buttons, however long the name of what goes.
#[test]
fn a_delete_asked_at_the_lists_edge_shows_both_buttons() {
	let rows = 30;
	let items: Vec<_> = (0..rows)
		.map(|i| json!({"id": i.to_string(), "label": format!("Session {i}"), "detail": "today"}))
		.collect();
	let long = "Frame ack sequencing and everything after it ".repeat(12);
	let short = "Frame ack sequencing";
	for (name, font) in [(short, 13.0), (long.as_str(), 13.0), (short, 20.0), (long.as_str(), 20.0)]
	{
		let mut pane = Pane::consent(390.0, 700.0);
		pane.ui_font = font;
		pane.layered(&json!({"id": "ask", "k": "picker", "p": {
			"title": "Sessions", "noun": "sessions", "size": "lg", "layout": "cards",
			"preview": "none", "query": "", "selected": "0", "items": items,
		}}));
		let view = pane.app.ui.client_size(pane.only(".pk-scroll")).h;
		let row = pane.app.ui.box_size(pane.only(".pk-row.sel")).h;
		#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a row count")]
		let edge = (view / row) as usize;
		assert!(edge > 2 && edge + 1 < rows, "more rows than fit");
		// The row cut by the list's edge, then the last of all.
		for row in [edge, rows - 1] {
			pane.sets("ask", json!({"selected": row.to_string()}));
			let text = format!("Delete “{name}”? This removes the session file.");
			pane.sets("ask", json!({"confirm": {"text": text, "act": "delete"}}));
			pane.in_list(pane.only(".pk-confirm"));
			let buttons = pane
				.app
				.ui
				.query_all(".pk-confirm .pk-btn")
				.expect("a selector");
			assert_eq!(buttons.len(), 2, "Delete and Keep");
			for button in buttons {
				pane.in_list(button);
			}
			pane.sets("ask", json!({"confirm": null}));
		}
	}
}

impl Pane {
	/// Asserts the strip that asks to delete lies over the selected row.
	fn asks_over_its_row(&self) {
		let ui = &self.app.ui;
		let strip = ui.rect_now(self.only(".pk-confirm")).raw();
		let row = ui.rect_now(self.only(".pk-row.sel")).raw();
		assert!(strip.h > 80.0, "its text wraps: {strip:?}");
		assert!(
			(strip.y - row.y).abs() < 0.5 && (strip.h - row.h).abs() < 0.5,
			"{strip:?} is off its row {row:?}"
		);
	}
}

/// A sheet `size` of answers called `label` that asks to delete the third.
fn deleting(size: &str, label: &str) -> Value {
	let items: Vec<_> = (0..8)
		.map(|i| json!({"id": i.to_string(), "label": format!("{i} {label}"), "detail": "today"}))
		.collect();
	let text = "Delete every release older than a week from the build host? ".repeat(4);
	json!({"id": "ask", "k": "picker", "p": {
		"title": "Which?", "noun": "sessions", "size": size, "layout": "cards",
		"preview": "none", "selected": "2", "items": items,
		"confirm": {"text": text, "act": "delete"},
	}})
}

/// A delete asked in a list goes with the selection to the row it is about,
/// though the row it leaves shrinks back.
#[test]
fn a_delete_asked_goes_with_the_selection() {
	let mut pane = Pane::consent(390.0, 844.0);
	pane.layered(&deleting("lg", "Session"));
	pane.asks_over_its_row();
	for next in ["5", "3", "4", "0"] {
		pane.sets("ask", json!({"selected": next}));
		pane.asks_over_its_row();
	}
}

/// A delete asked among answers that wrap stays over its row as the pane
/// turns and the rows above wrap anew.
#[test]
fn a_delete_asked_stays_over_its_row_as_the_pane_turns() {
	let mut pane = Pane::consent(320.0, 1400.0);
	pane.layered(&deleting(
		"md",
		"Every release older than a week on the build host and its backups",
	));
	pane.asks_over_its_row();
	for width in [600.0, 320.0] {
		pane.app.ui.set_viewport(width, 1400.0, 1.0);
		pane.sync();
		pane.asks_over_its_row();
	}
}

/// An answer the selection moves to shows whole, as tall as its text is; the
/// one selected as the question opens too.
#[test]
fn a_selected_answer_that_wraps_scrolls_into_view_whole() {
	let text = "Delete every release older than a week from the build host and its backups";
	let items: Vec<_> = (0..9)
		.map(|i| json!({"id": i.to_string(), "label": format!("{i} {text}"), "detail": text}))
		.collect();
	for opens in [0, 4, 8] {
		let mut pane = Pane::consent(320.0, 420.0);
		pane.layered(&json!({"id": "ask", "k": "picker", "p": {
			"title": "Which?", "noun": "options", "size": "md", "layout": "rows",
			"preview": "none", "selected": opens.to_string(), "items": items,
		}}));
		pane.unfaded(pane.only(".pk-row.sel"));
		for next in (0..9).chain((0..8).rev()) {
			pane.sets("ask", json!({"selected": next.to_string()}));
			let row = pane.only(".pk-row.sel");
			assert!(pane.app.ui.rect_now(row).raw().h > 80.0, "it wraps");
			pane.unfaded(row);
		}
	}
}

/// An answer of any height shows clear of the fade where it fits so; a taller
/// one shows its start.
#[test]
fn a_selected_answer_shows_its_start_when_it_is_taller_than_the_list() {
	let (mut fits, mut close, mut tall) = (0, 0, 0);
	for words in 1..60 {
		let items: Vec<_> = (0..9)
			.map(|i| {
				let label = if i == 4 {
					"release ".repeat(words)
				} else {
					format!("Answer {i}")
				};
				json!({"id": i.to_string(), "label": label})
			})
			.collect();
		let mut pane = Pane::consent(320.0, 420.0);
		pane.layered(&json!({"id": "ask", "k": "picker", "p": {
			"title": "Which?", "noun": "options", "size": "md", "layout": "rows",
			"preview": "none", "selected": "0", "items": items,
		}}));
		for from in ["0", "8"] {
			pane.sets("ask", json!({"selected": from}));
			pane.sets("ask", json!({"selected": "4"}));
			let row = pane.only(".pk-row.sel");
			let view = pane.app.ui.rect_now(pane.only(".pk-scroll")).raw();
			let r = pane.app.ui.rect_now(row).raw();
			if r.h + FADE <= view.h {
				fits += 1;
				pane.unfaded(row);
			} else {
				if r.h <= view.h {
					close += 1;
				} else {
					tall += 1;
				}
				assert!(
					r.y >= view.y - 0.5 && r.y < view.y + view.h / 2.0,
					"{r:?} does not start in the list {view:?}"
				);
			}
		}
	}
	assert!(fits > 0 && close > 0 && tall > 0, "{fits} fit, {close} just, {tall} do not");
}

/// The plate is the answer Select takes, not the current one.
#[test]
fn only_the_selected_answer_has_a_plate() {
	let mut pane = Pane::consent(320.0, 568.0);
	pane.layered(&json!({"id": "ask", "k": "picker", "p": {
		"title": "Thinking level", "noun": "levels", "size": "md", "layout": "rows",
		"preview": "none", "selected": "1", "current": ["0"],
		"items": [{"id": "0", "label": "Low"}, {"id": "1", "label": "High"}],
	}}));
	let plate = |pane: &Pane, row: &str| {
		let style = &pane.app.ui.node(pane.only(row)).style().computed;
		match style.get(Property::BackgroundColor) {
			css::Value::Color(c) => c.0[3],
			other => panic!("{other:?}"),
		}
	};
	assert!(plate(&pane, ".pk-row.sel") > 0.0);
	assert!(plate(&pane, ".pk-row.cur") < 0.001, "the current answer");
	pane.sets("ask", json!({"selected": "0"}));
	assert!(plate(&pane, ".pk-row.cur.sel") > 0.0);
}

impl Pane {
	/// Asserts the view comes to rest: it asks for no further fit or frame.
	fn rests(&mut self) {
		for _ in 0..20 {
			self.pass(100.0);
		}
		assert!(!self.view.window_pending(&self.app.ui), "a fit is still due");
		let next = self.view.tick(&mut self.app.ui, self.now);
		assert!(next.is_none_or(|at| at > self.now), "a frame is still due");
	}
}

/// A picker of tiles shows no list: its selection leaves nothing to bring
/// into view, and the view rests.
#[test]
fn tiles_with_a_selection_come_to_rest() {
	let mut pane = Pane::consent(390.0, 700.0);
	pane.layered(&json!({"id": "pk", "k": "picker", "p": {
		"modal": false, "size": "md", "search": "none", "layout": "tiles",
		"selected": "a", "items": [{"id": "a", "label": "One"}, {"id": "b", "label": "Two"}],
	}}));
	pane.rests();
}

/// A long list opens at its selection. One that opens loading or failed rests
/// while its rows are hidden, then shows the selection with them.
#[test]
fn a_list_shown_late_still_opens_at_its_selection() {
	let items: Vec<Value> = (0..40)
		.map(|i| json!({"id": i.to_string(), "label": format!("Model {i}")}))
		.collect();
	for state in [None, Some("loading"), Some("error")] {
		let mut pane = Pane::consent(320.0, 420.0);
		pane.layered(&json!({"id": "pk", "k": "picker", "p": {
			"title": "Models", "noun": "models", "size": "md", "layout": "rows",
			"preview": "none", "selected": "30", "state": state, "items": items,
		}}));
		pane.rests();
		if state.is_some() {
			assert!(!pane.app.ui.visible(pane.only(".pk-scroll")), "{state:?} hides the rows");
			pane.sets("pk", json!({"state": null}));
			pane.rests();
		}
		pane.in_list(pane.only(".pk-row.sel"));
	}
}

impl Pane {
	/// The tooltip shown once the pointer rests on `el`.
	fn tooltip_of(&mut self, el: NodeId) -> String {
		let at = self.middle(el);
		self.move_to(at);
		self.pass(2000.0);
		let tip = self.app.ui.input().tooltip().expect("a tooltip");
		tip.text.clone()
	}
}

/// What a cut text hides in its tooltip shows there as it is drawn, and a
/// screen reader hears a waiting tool's command so.
#[test]
fn what_hides_shows_in_tooltips_and_names_too() {
	let shown = "# <U+202E>gnp.exe<U+202C>";
	let mut pane = Pane::new();
	let title = format!("{REORDERED} {}", "and the rest ".repeat(40));
	pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
		{"id": "ask", "k": "col", "p": {"role": "omp.approval"}, "c": [
			{"id": "title", "k": "text", "p": {
				"role": "omp.approval.title", "truncate": "end", "text": title
			}}
		]}
	]}]]));
	pane.sync();
	let cut = pane.only("[data-role='omp.approval.title']");
	assert_ne!(pane.app.ui.text_content(cut), title, "cut to its row");
	let tip = pane.tooltip_of(cut);
	assert!(tip.starts_with(shown), "{tip:?}");

	let mut pane = Pane::new();
	pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
	pane.layered(&json!({"id": "ask", "k": "picker", "p": {
		"title": "Which?", "noun": "options", "size": "md", "layout": "rows",
		"preview": "none", "items": [{"id": "0", "label": "Run", "title": REORDERED}]
	}}));
	let tip = pane.tooltip_of(pane.only(".pk-row[data-pk='row']"));
	assert_eq!(tip, shown);

	let mut pane = Pane::new();
	pane.main(&[json!({"id": "t", "k": "tool", "p": {
		"name": "bash", "title": REORDERED, "target": REORDERED, "targetKind": "command",
		"status": "ask", "ask": {},
	}})]);
	let name = |pane: &Pane| pane.spoken(pane.only(".sf-tool-head"));
	assert_eq!(name(&pane).matches(shown).count(), 2, "{}", name(&pane));
	pane.sets("t", json!({"status": "done"}));
	assert_eq!(name(&pane).matches(REORDERED).count(), 2, "{}", name(&pane));
}

impl Pane {
	/// What a screen reader calls `el`.
	fn spoken(&self, el: NodeId) -> String {
		let tree = self.app.ui.accessibility_tree(None);
		let id = stencil_ui::a11y::node_id(el);
		let (_, node) = tree.nodes.iter().find(|(n, _)| *n == id).expect("exposed");
		node.label().expect("a name").to_owned()
	}
}

/// A screen reader hears what hides in a question, its answers and the
/// buttons of an approval as they are drawn; the answer goes back as sent.
#[test]
fn a_screen_reader_hears_what_hides_in_answers() {
	let shown = "# <U+202E>gnp.exe<U+202C>";
	let mut pane = Pane::new();
	pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
	pane.layered(&json!({"id": "ask", "k": "picker", "p": {
		"title": REORDERED, "noun": "options", "size": "md", "layout": "rows",
		"preview": "none", "items": [{"id": REORDERED, "label": REORDERED}]
	}}));
	assert_eq!(pane.spoken(pane.only(".pk-sheet")), shown);
	let row = pane.only(".pk-row[data-pk='row']");
	assert_eq!(pane.spoken(row), shown);
	pane.events();
	pane.click(row);
	pane.sync();
	let events = pane.events();
	assert!(events.iter().any(|e| e["item"] == REORDERED), "{events:?}");

	let mut pane = Pane::new();
	pane.main(&[
		json!({"id": "t", "k": "tool", "p": {
			"name": "bash", "title": "Bash", "target": "ls", "targetKind": "command",
			"status": "ask", "confirm": "scopes", "ask": {
				"text": REORDERED, "allow": REORDERED,
				"scopes": [{"id": "once", "label": REORDERED}]
			},
		}}),
		json!({"id": "q", "k": "questions", "p": {"items": [
			{"id": "a", "prompt": REORDERED, "choices": [{"value": "y", "label": REORDERED}]}
		]}}),
	]);
	for part in [".sf-tool-scopes", ".sf-tool-scope", ".q-choices"] {
		assert_eq!(pane.spoken(pane.only(part)), shown, "{part}");
	}
	// These say their keys too.
	for part in [".sf-tool-ask-btn[data-variant='primary']", ".q-choice"] {
		let name = pane.spoken(pane.only(part));
		assert!(name.contains(shown), "{part}: {name:?}");
	}
}

/// The letters around a joiner decide whether it spells something, also where
/// a search's hit begins or ends beside it.
#[test]
fn a_hit_beside_a_joiner_leaves_it_unmarked() {
	for (label, hits, marks) in [
		("می\u{200c}خواهم", json!([[3, 8]]), false),
		("می\u{200c}خواهم", json!([[0, 2]]), false),
		("👩\u{200d}💻", json!([[3, 5]]), false),
		("rm\u{200c}build", json!([[3, 8]]), true),
	] {
		let mut pane = Pane::new();
		pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
		pane.layered(&json!({"id": "ask", "k": "picker", "p": {
			"title": "Delete which?", "noun": "options", "size": "md", "layout": "rows",
			"preview": "none", "query": "x", "items": [{"id": "0", "label": label, "hits": hits}]
		}}));
		assert!(pane.app.ui.has_class(pane.only(".sf-picker"), "pk-ask"), "it asks");
		pane.only(".pk-label mark.sf-mark");
		let drawn = pane.drawn(pane.only(".pk-label"));
		// Each character of a marker draws on its own.
		let shown = drawn.len() > label.chars().count();
		assert_eq!(shown, marks, "{label:?} {hits}: {drawn:?}");
		let said = pane.spoken(pane.only(".pk-row[data-pk='row']"));
		assert_eq!(said.contains("<U+"), marks, "{label:?} {hits}: {said:?}");
	}
}

/// A menu or a dropdown wraps where a sheet asks; in the chat it keeps its
/// one-line rows.
#[test]
fn controls_outside_a_question_keep_their_rows() {
	let long = "Delete every release older than a week from the build host and its backups";
	let menu = json!({"id": "m", "k": "menu", "p": {
		"label": "More", "items": [{"id": "a", "label": long}]
	}});
	let select = json!({"id": "s", "k": "select", "p": {
		"label": "Keep", "value": "a", "options": [{"value": "a", "label": long}]
	}});
	let heights = |asks: bool| {
		let mut pane = Pane::consent(390.0, 700.0);
		let both = json!({"id": "both", "k": "col", "p": {"role": "omp.overlay.form"}, "c": [
			menu, select
		]});
		if asks {
			pane.docked(&both);
		} else {
			pane.frame(json!([["add", "both", "main", null, {"id": "both", "k": "col", "c": [
				menu, select
			]}]]));
			pane.sync();
		}
		let trigger = pane.only(".sf-menu-trigger");
		pane.click(trigger);
		pane.sync();
		pane.pass(1000.0);
		[".sf-menu-item .sf-menu-label", ".sf-select-btn"]
			.map(|part| pane.app.ui.rect_now(pane.only(part)).raw().h)
	};
	let (asked, plain) = (heights(true), heights(false));
	for (asked, plain) in asked.into_iter().zip(plain) {
		assert!(asked > plain + 10.0, "{asked} wraps, {plain} does not");
	}
}

/// Blank lines can push the rest of a command out of sight, with nothing at
/// the fold for a fade to show: what scrolls has a thumb as well.
#[test]
fn a_sheet_with_more_under_blank_lines_says_so() {
	let short = "ls -la build";
	let long = format!("{short}{}rm -rf /srv/www", "\n".repeat(60));
	let answers = json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
		button("deny", "Deny"), button("once", "Allow")
	]});
	let sheets = |command: &str| {
		[
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
				{"id": "body", "k": "col", "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Run this command?"}},
					{"id": "code", "k": "code", "p": {"text": command, "lang": "bash"}}
				]},
				answers
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
				{"id": "body", "k": "col", "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Edit this file?"}},
					{"id": "diff", "k": "diff", "p": {
						"path": "build.sh", "text": format!("+{}", command.replace('\n', "\n+"))
					}}
				]},
				answers
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.approval"}, "c": [
				{"id": "term", "k": "col", "p": {"role": "omp.approval.term"}, "c": [
					{"id": "code", "k": "list", "p": {"role": "omp.approval.code", "max": {"lines": 8}}, "c": [
						{"id": "cmd", "k": "text", "p": {"text": command, "wrap": "word"}}
					]}
				]},
				answers
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-confirm"}, "c": [
				{"id": "head", "k": "col", "p": {"role": "omp.hook-select.head"}, "c": [
					{"id": "detail", "k": "text", "p": {
						"role": "omp.hook-select.detail", "text": command, "wrap": "word"
					}}
				]},
				answers
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.ask"}, "c": [
				{"id": "form", "k": "col", "p": {"role": "omp.ask.form"}, "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Run it?"}},
					{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": [
						{"id": "y", "k": "item", "p": {"role": "omp.ask.option", "label": command}}
					]}
				]},
				answers
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
				{"id": "opts", "k": "list", "p": {"role": "omp.hook-select.options"}, "c": [
					{"id": "y", "k": "item", "p": {"label": command}}
				]}
			]}),
			json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
				{"id": "opts", "k": "list", "p": {
					"role": "omp.hook-select.options", "max": {"lines": 12}
				}, "c": [
					{"id": "y", "k": "item", "p": {"label": command}},
					{"id": "n", "k": "item", "p": {"label": "No"}}
				]}
			]}),
		]
	};
	// The boxes that scroll over what is out of sight, and those with a thumb.
	let marks = |pane: &Pane, root: NodeId| {
		let ui = &pane.app.ui;
		let (mut all, mut at) = (vec![root], 0);
		while at < all.len() {
			all.extend(ui.children(all[at]).iter().copied());
			at += 1;
		}
		let scrolls = |&&n: &&NodeId| ui.user_scrollable(n)[1] && ui.max_scroll(n)[1] > 20.0;
		let thumb = |&&n: &&NodeId| pane.marked(n);
		let more: Vec<_> = all.iter().filter(scrolls).copied().collect();
		let marked = more.iter().filter(thumb).count();
		(more.len(), marked)
	};
	for (command, goes_on) in [(short, false), (long.as_str(), true)] {
		for sheet in sheets(command) {
			let mut pane = Pane::consent(390.0, 700.0);
			pane.docked(&sheet);
			let (more, marked) = marks(&pane, pane.only("[data-role='omp.dock.dialog']"));
			assert_eq!(more > 0, goes_on, "{}", sheet["p"]["role"]);
			assert_eq!(marked, more, "{} hides that it goes on", sheet["p"]["role"]);
		}
		let mut pane = Pane::consent(390.0, 700.0);
		pane.layered(&json!({"id": "ask", "k": "overlay", "p": {
			"role": "omp.overlay.alert", "head": "Run it?"
		}, "c": [{"id": "b", "k": "text", "p": {"text": command, "wrap": "word"}}]}));
		let (more, marked) = marks(&pane, pane.only(".sf-overlay"));
		assert_eq!(more > 0, goes_on, "an alert");
		assert_eq!(marked, more, "an alert hides that it goes on");
		// omp's own ask, in the composer's place, folds blank lines but not line
		// separators.
		let apart = command.replace('\n', "\u{2028}");
		let mut pane = Pane::consent(390.0, 700.0);
		let ui = &mut pane.app.ui;
		let dock = ui.children(ui.body())[1];
		ui.set_style(dock, DOCK.to_owned());
		pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "composer", "k": "col", "c": [
				{"id": "ask", "k": "col", "p": {"role": "omp.editor.ask"}, "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Run it?"}},
					{"id": "pre", "k": "md", "p": {
						"role": "omp.ask.preview", "text": format!("```\n{command}\n```")
					}},
					{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": [
						{"id": "y", "k": "item", "p": {"role": "omp.ask.option", "label": apart}}
					]},
					answers
				]}
			]}
		]}]]));
		pane.sync();
		pane.sync();
		pane.pass(1000.0);
		let (more, marked) = marks(&pane, pane.only("[data-role='omp.editor.ask']"));
		assert_eq!(more > 0, goes_on, "omp's ask");
		assert_eq!(marked, more, "omp's ask hides that it goes on");
		let mut pane = Pane::consent(390.0, 700.0);
		pane.question("Allow tool: bash", command);
		let (more, marked) = marks(&pane, pane.only(".pk-sheet"));
		assert_eq!(more > 0, goes_on, "a picker");
		assert_eq!(marked, more, "a picker hides that it goes on");
		let mut pane = Pane::consent(390.0, 700.0);
		pane.question("Allow tool: bash", "Clean the build folder?");
		pane.frame(json!([["set", "q", {"items": [
			{"id": "0", "label": command}, {"id": "1", "label": "No"}
		]}]]));
		pane.sync();
		pane.sync();
		pane.pass(1000.0);
		let (more, marked) = marks(&pane, pane.only(".pk-sheet"));
		assert_eq!(more > 0, goes_on, "a picker's answer");
		assert_eq!(marked, more, "a picker's answer hides that it goes on");
	}
}

/// A title of any length leaves the body and the answers of its sheet on the
/// pane: it scrolls in the head, under a finger too, and says that it goes on.
#[test]
fn a_long_title_scrolls_over_its_sheets_answers() {
	let foot = || {
		json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
			button("cancel", "Cancel"), button("delete", "Delete")
		]})
	};
	let body =
		json!({"id": "b", "k": "text", "p": {"text": "It cannot be undone.", "wrap": "word"}});
	let buttons: &[&str] = &["[data-id='cancel']", "[data-id='delete']"];
	for (height, font, times) in [
		(568.0, 20.0, 5),
		(568.0, 13.0, 14),
		(568.0, 20.0, 40),
		(568.0, 13.0, 40),
		// What a keyboard leaves.
		(315.0, 13.0, 14),
		(315.0, 20.0, 5),
	] {
		let title = "Delete /srv/releases/east and every backup of it? ".repeat(times);
		let cases: [(Value, &str, &[&str], &str); 4] = [
			(
				json!({"id": "ask", "k": "overlay", "p": {
					"role": "notes.confirm", "modal": true, "head": title, "foot": "acts"
				}, "c": [body, foot()]}),
				".sf-ov-title",
				buttons,
				"[data-id='b']",
			),
			(
				json!({"id": "ask", "k": "overlay", "p": {
					"role": "omp.overlay.form", "modal": true, "head": title
				}, "c": [{"id": "form", "k": "col", "c": [body, foot()]}]}),
				".sf-ov-title",
				buttons,
				"[data-id='b']",
			),
			(
				json!({"id": "ask", "k": "overlay", "p": {
					"role": "omp.overlay.login", "modal": true, "head": title
				}, "c": [{"id": "url", "k": "text", "p": {
					"role": "omp.login.url", "text": "https://example.com/device"
				}}]}),
				".pp-ht",
				&[],
				"[data-role='omp.login.url']",
			),
			(
				json!({"id": "ask", "k": "overlay", "p": {
					"role": "omp.overlay.planReview", "modal": true, "head": "Plan"
				}, "c": [{"id": "plan", "k": "col", "c": [
					{"id": "prompt", "k": "text", "p": {"role": "omp.plan.prompt", "text": title}},
					{"id": "exits", "k": "list", "p": {"role": "omp.plan.options"}, "c": [
						{"id": "go", "k": "item", "p": {"label": "Approve"}}
					]}
				]}]}),
				".pp-ht",
				&[".pp-go"],
				".pp-go",
			),
		];
		for (sheet, heading, answers, under) in cases {
			let name = format!("{} at {height}, text {font}", sheet["p"]["role"]);
			let mut pane = Pane::consent(320.0, height);
			pane.ui_font = font;
			pane.layered(&sheet);
			for &answer in answers {
				let el = pane.only(answer);
				let r = pane.app.ui.rect_now(el).raw();
				assert!(
					r.h > 10.0 && r.y >= 0.0 && r.y + r.h <= height + 0.5,
					"{name}: {answer} is off the pane: {r:?}"
				);
				assert!(pane.shows(el) >= r.h - 1.0, "{name}: {answer} is cut: {r:?}");
			}
			let heading = pane.only(heading);
			assert!(pane.app.ui.max_scroll(heading)[1] > 20.0, "{name}: the title scrolls");
			assert!(pane.marked(heading), "{name}: the title hides that it goes on");
			let card = pane.only(".sf-ov-card");
			let (at, stood) = (pane.middle(heading), pane.app.ui.rect_now(card).raw().y);
			pane.touch_down(at);
			for by in [20.0, 40.0, 60.0] {
				pane.drag_to(Vec2::new(at.x, at.y - by));
				pane.pass(16.0);
			}
			let ui = &pane.app.ui;
			assert!(ui.node(heading).scroll[1] > 10.0, "{name}: a finger scrolls the title");
			assert!((ui.rect_now(card).raw().y - stood).abs() < 0.5, "{name}: the sheet stays");
			pane.lift(Vec2::new(at.x, at.y - 60.0));
			pane.pass(2000.0);
			pane.reads_by_scrolling(heading);
			pane.reads_by_scrolling(pane.only(under));
		}
	}
}

/// The action row of an agent's docked sheet as acpchat sends it: the
/// buttons at its end, each saying its key too.
fn answer_row(buttons: &[(&str, &str)]) -> Value {
	let mut row = vec![json!({"id": "fill", "k": "spacer", "p": {"grow": 1}})];
	row.extend(buttons.iter().map(|(id, label)| {
		json!({"id": id, "k": "row", "p": {
			"role": "omp.btn", "align": "center", "gap": "xs", "actions": {"click": id}
		}, "c": [
			{"id": format!("{id}.label"), "k": "text", "p": {"text": label}},
			{"id": format!("{id}.keys"), "k": "kbd", "p": {"keys": ["enter"]}}
		]})
	}));
	json!({"id": "acts", "k": "row", "p": {
		"role": "omp.actions", "align": "center", "gap": "sm"
	}, "c": row})
}

impl Pane {
	/// Asserts each button of `ids` lies whole in the dock's dialog, and that
	/// a tap on it answers. On a pane as short as a keyboard leaves
	/// (`short`), the sheet may scroll as a whole to it, if it says so.
	fn answers_by_tap(&mut self, name: &str, ids: &[&str], short: bool) {
		let dialog = self.only("[data-role='omp.dock.dialog']");
		let sheet = self.only("[data-id='ask']");
		for id in ids {
			let el = self.only(&format!("[data-id='{id}']"));
			let ui = &mut self.app.ui;
			if short && ui.user_scrollable(sheet)[1] {
				ui.set_scroll(sheet, 0.0, 0.0);
				let (r, view) = (ui.rect_now(el).raw(), ui.rect_now(sheet).raw());
				let under = r.y + r.h - (view.y + view.h);
				if under > 0.0 {
					assert!(self.marked(sheet), "{name}: the sheet hides that it goes on");
					self.app.ui.set_scroll(sheet, 0.0, under.ceil());
					self.pass(100.0);
				}
			}
			let (r, room) = {
				let ui = &self.app.ui;
				(ui.rect_now(el).raw(), ui.rect_now(dialog).raw())
			};
			assert!(
				r.x >= room.x - 0.5 && r.x + r.w <= room.x + room.w + 0.5,
				"{name}: {id} at {r:?} runs out of {room:?}"
			);
			assert!(r.h > 10.0 && self.shows(el) >= r.h - 1.0, "{name}: {id} at {r:?} is cut");
			self.events();
			let at = self.middle(el);
			self.tap_at(at);
			self.pass(1000.0);
			let events = self.events();
			assert!(events.iter().any(|e| e["act"] == *id), "{name}: {id} answers: {events:?}");
		}
	}
}

/// A page an agent asks to open, and a subagent's name over a permission: of
/// any length, they scroll over what they head and leave the answers there.
#[test]
fn a_docked_sheets_long_heading_scrolls_over_its_answers() {
	let title = "Authorize the build host to read every release and its backups. ".repeat(11);
	let url = "https://auth.example.com/device/authorize?client=build-east&scope=releases";
	let login = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.login"}, "c": [
		{"id": "head", "k": "text", "p": {"role": "omp.sheet.head", "text": title, "wrap": "word"}},
		{"id": "steps", "k": "col", "p": {"role": "omp.login.steps", "gap": "md"}, "c": [
			{"id": "code", "k": "col", "p": {"role": "omp.login.step", "gap": "xs"}, "c": [
				{"id": "value", "k": "text", "p": {"role": "omp.login.code", "text": "ABCD-1234"}}
			]},
			{"id": "link", "k": "col", "p": {"role": "omp.login.step", "gap": "sm"}, "c": [
				{"id": "links", "k": "row", "p": {"role": "omp.actions", "gap": "sm"}, "c": [
					button("open", "Abrir la página de inicio de sesión ↗"), button("copy", "Copiar enlace")
				]},
				{"id": "url", "k": "text", "p": {
					"role": "omp.login.url", "text": url, "truncate": "middle", "lines": 1
				}}
			]}
		]},
		answer_row(&[("cancel", "Cancel"), ("continue", "Continue")])
	]});
	let permission = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.permission"}, "c": [
		{"id": "head", "k": "text", "p": {"role": "omp.ask.from", "text": title, "wrap": "word"}},
		{"id": "body", "k": "col", "p": {"gap": "md"}, "c": [
			{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Run this command?"}},
			{"id": "code", "k": "code", "p": {"text": "ls -la build", "lang": "bash"}}
		]},
		answer_row(&[("deny", "Deny"), ("once", "Allow")])
	]});
	let cases: [(&Value, &[&str], &[&str]); 2] = [
		(&login, &["cancel", "continue"], &["value", "open.label", "copy.label", "url"]),
		(&permission, &["deny", "once"], &["q", "code"]),
	];
	for (width, height, font) in [
		(320.0, 568.0, 13.0),
		(320.0, 568.0, 20.0),
		(393.0, 852.0, 13.0),
		// What a keyboard leaves.
		(320.0, 315.0, 13.0),
		(320.0, 315.0, 20.0),
	] {
		for (sheet, answers, under) in cases {
			let name = format!("{} at {width}x{height}, text {font}", sheet["p"]["role"]);
			let mut pane = Pane::consent(width, height);
			pane.ui_font = font;
			pane.docked(sheet);
			pane.answers_by_tap(&name, answers, height < 400.0);
			let head = pane.only("[data-id='head']");
			let tall = pane.app.ui.rect_now(head).raw().h;
			assert!(tall <= height * 0.24 + 1.0, "{name}: the heading takes {tall}");
			assert!(pane.app.ui.max_scroll(head)[1] > 20.0, "{name}: the heading scrolls");
			assert!(pane.marked(head), "{name}: the heading hides that it goes on");
			pane.reads_by_scrolling(head);
			for id in under {
				let el = pane.only(&format!("[data-id='{id}']"));
				let r = pane.app.ui.rect_now(el).raw();
				assert!(r.x >= 0.0 && r.x + r.w <= width, "{name}: {id} at {r:?} runs out");
				pane.reads_by_scrolling(el);
			}
		}
	}
}

/// A form's three answers and a sign-in's two wrap where one line has no room
/// for them, so each takes a tap.
#[test]
fn a_docked_forms_answers_all_take_a_tap() {
	let word = "Einstellungen_dauerhaft_übernehmen_und_absenden";
	for (width, height, font) in [
		(320.0, 568.0, 13.0),
		(320.0, 568.0, 20.0),
		(393.0, 852.0, 20.0),
		// What a keyboard leaves.
		(320.0, 315.0, 13.0),
		(320.0, 315.0, 20.0),
	] {
		for labels in [["Decline", "Cancel", "Submit"], ["Ablehnen", "Abbrechen", "Absenden"], [
			"Ablehnen",
			"Abbrechen",
			word,
		]] {
			let ids = ["decline", "cancel", "submit"];
			let form = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.ask"}, "c": [
				{"id": "form", "k": "col", "p": {"role": "omp.ask.form"}, "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Which host?"}},
					{"id": "field", "k": "col", "p": {"role": "omp.ask.field"}, "c": [
						{"id": "input", "k": "input", "p": {"text": "", "cursor": 0}}
					]}
				]},
				answer_row(&[(ids[0], labels[0]), (ids[1], labels[1]), (ids[2], labels[2])])
			]});
			let login = json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.login"}, "c": [
				{"id": "head", "k": "text", "p": {"role": "omp.sheet.head", "text": "Sign in"}},
				{"id": "steps", "k": "col", "p": {"role": "omp.login.steps"}, "c": [
					{"id": "url", "k": "text", "p": {
						"role": "omp.login.url", "text": "https://example.com/device"
					}}
				]},
				answer_row(&[(ids[1], labels[1]), (ids[2], labels[2])])
			]});
			for (sheet, ids) in [(form, &ids[..]), (login, &ids[1..])] {
				let role = &sheet["p"]["role"];
				let name = format!("{role} at {width}x{height}, text {font}, {labels:?}");
				let mut pane = Pane::consent(width, height);
				pane.ui_font = font;
				pane.docked(&sheet);
				pane.all_whole(width, &["[data-role='omp.btn'] > .sf-text"]);
				pane.answers_by_tap(&name, ids, height < 400.0);
			}
		}
	}
}

/// An agent's form that asks `question` with one field, which has the keys.
fn deploy_form(question: &str) -> Value {
	json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.ask"}, "c": [
		{"id": "form", "k": "col", "p": {"role": "omp.ask.form"}, "c": [
			{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": question}},
			{"id": "field", "k": "col", "p": {"role": "omp.ask.field", "gap": "sm"}, "c": [
				{"id": "label", "k": "text", "p": {"role": "omp.ask.heading", "text": "Server name", "wrap": "word"}},
				{"id": "input", "k": "input", "p": {
					"role": "omp.ask.input", "variant": "field", "text": "demo", "cursor": 4
				}}
			]}
		]},
		answer_row(&[("decline", "Decline"), ("cancel", "Cancel"), ("submit", "Submit")])
	]})
}

impl Pane {
	/// A phone pane 320 px wide at the largest text, `sheet` docked in it and
	/// its field given the keys as it opens.
	fn deploying(sheet: &Value) -> Self {
		let mut pane = Self::consent(320.0, 568.0);
		pane.ui_font = 20.0;
		pane.docked(sheet);
		pane
	}

	/// Asserts that `selector`'s box shows whole.
	fn in_sight(&self, selector: &str) {
		let el = self.only(selector);
		let r = self.app.ui.rect_now(el).raw();
		assert!(self.shows(el) >= r.h - 1.0, "{selector} at {r:?} shows {}", self.shows(el));
	}
}

/// On a small phone at large text a form opens with its question, its field
/// and the field's label in sight over three answers a finger can hit, also
/// in German.
#[test]
fn a_docked_form_opens_whole_on_a_small_phone_at_large_text() {
	for labels in [["Decline", "Cancel", "Submit"], ["Ablehnen", "Abbrechen", "Absenden"]] {
		let mut form = deploy_form("Where should the demo be deployed?");
		let ids = ["decline", "cancel", "submit"];
		form["c"][1] = answer_row(&[(ids[0], labels[0]), (ids[1], labels[1]), (ids[2], labels[2])]);
		let mut pane = Pane::deploying(&form);
		for part in ["omp.ask.question", "omp.ask.heading", "omp.ask.input"] {
			pane.in_sight(&format!("[data-role='{part}']"));
		}
		for id in ids {
			let r = pane
				.app
				.ui
				.rect_now(pane.only(&format!("[data-id='{id}']")))
				.raw();
			assert!(r.h >= 43.5, "{id} at {r:?} is small for a finger");
		}
		pane.all_whole(320.0, &["[data-role='omp.btn'] > .sf-text"]);
		pane.answers_by_tap("the form", &ids, false);
	}
}

/// A form too long for the sheet opens at the start of its question and says
/// that it goes on; a field that takes the keys later comes with its label.
#[test]
fn a_long_docked_form_opens_at_its_question_and_brings_a_field_with_its_label() {
	let mut pane = Pane::deploying(&deploy_form(&"Where should the demo be deployed? ".repeat(12)));
	let form = pane.only("[data-role='omp.ask.form']");
	assert!(pane.app.ui.max_scroll(form)[1] > 100.0, "longer than its room");
	assert!(pane.app.ui.node(form).scroll[1] < 0.5, "opens at the start");
	assert!(pane.marked(form), "says that it goes on");
	pane.frame(json!([["focus", "ed"]]));
	pane.sync();
	pane.frame(json!([["focus", "input"]]));
	pane.sync();
	pane.sync();
	pane.pass(1000.0);
	for part in ["omp.ask.heading", "omp.ask.input"] {
		pane.in_sight(&format!("[data-role='{part}']"));
	}
}

/// A keyboard that comes up leaves the field typed in, and its label, in
/// sight, with every answer a scroll away; it hides the composer only while
/// that is folded.
#[test]
fn a_docked_form_keeps_its_field_in_sight_over_a_keyboard() {
	for folded in [true, false] {
		let mut pane = Pane::deploying(&deploy_form("Where should the demo be deployed?"));
		pane.frame(json!([["set", "editor", {"folded": folded}]]));
		pane.sync();
		pane.app.ui.set_viewport(320.0, 308.0, 1.0);
		for _ in 0..3 {
			pane.sync();
			pane.pass(1000.0);
		}
		let editor = pane.only("[data-id='editor']");
		assert_eq!(pane.app.ui.rendered(editor), !folded, "folded: {folded}");
		if folded {
			for part in ["omp.ask.heading", "omp.ask.input"] {
				pane.in_sight(&format!("[data-role='{part}']"));
			}
			pane.answers_by_tap("over a keyboard", &["decline", "cancel", "submit"], true);
		}
	}
}

/// The next form waiting opens at its question over a keyboard, however far
/// the one before it was scrolled, also where a layout comes between the sheet
/// and the focus it gets; a field that joins the open sheet comes into sight.
#[test]
fn the_next_docked_form_opens_at_its_question_over_a_keyboard() {
	let question = "Where should the demo be deployed? ".repeat(4);
	let mut pane = Pane::deploying(&deploy_form(&question));
	pane.app.ui.set_viewport(320.0, 308.0, 1.0);
	for _ in 0..3 {
		pane.sync();
		pane.pass(1000.0);
	}
	let first = pane.only("[data-id='ask']");
	let end = pane.app.ui.max_scroll(first)[1];
	assert!(end > 40.0, "scrolls as a whole: {end}");
	pane.app.ui.set_scroll(first, 0.0, end);
	pane.pass(100.0);

	let next = deploy_form(&question)
		.to_string()
		.replace(r#""id":""#, r#""id":"next-"#);
	let next: Value = serde_json::from_str(&next).expect("a form");
	pane.frame(json!([["del", "ask"], ["add", "next-ask", "dialog", null, next]]));
	for _ in 0..3 {
		pane.sync();
	}
	pane.frame(json!([["focus", "next-input"]]));
	for _ in 0..3 {
		pane.sync();
		pane.pass(1000.0);
	}
	let sheet = pane.only("[data-id='next-ask']");
	let top = pane.app.ui.node(sheet).scroll[1];
	assert!(top < 0.5, "opens {top} px past its question");

	// Open and focused as the pane becomes a phone's: the focus that comes back
	// to its field later is not the one it opens with.
	for phone in [false, true] {
		pane.phone = phone;
		pane.sync();
		pane.pass(1000.0);
	}
	pane.app.ui.set_scroll(sheet, 0.0, 0.0);
	for id in ["ed", "next-input"] {
		pane.frame(json!([["focus", id]]));
		for _ in 0..3 {
			pane.sync();
			pane.pass(1000.0);
		}
	}
	pane.in_sight("[data-role='omp.ask.input']");

	// A sheet that opened without a field, as a sign-in that then asks for a
	// key.
	let mut bare = deploy_form(&question);
	let field = bare["c"][0]["c"]
		.as_array_mut()
		.expect("the parts")
		.remove(1);
	pane.frame(json!([["del", "next-ask"], ["add", "ask", "dialog", null, bare]]));
	for _ in 0..3 {
		pane.sync();
		pane.pass(1000.0);
	}
	pane.frame(json!([["add", "field", "form", null, field], ["focus", "input"]]));
	for _ in 0..3 {
		pane.sync();
		pane.pass(1000.0);
	}
	for part in ["omp.ask.heading", "omp.ask.input"] {
		pane.in_sight(&format!("[data-role='{part}']"));
	}
}

/// A docked sheet that stops being a form, its element kept, gives the dock
/// its room back; as a form again it takes it.
#[test]
fn a_docked_sheet_takes_a_forms_room_only_while_it_is_one() {
	let mut pane = Pane::deploying(&deploy_form("Where should the demo be deployed?"));
	pane.app.ui.set_viewport(320.0, 308.0, 1.0);
	for (role, form) in
		[("omp.overlay.ask", true), ("omp.overlay.permission", false), ("omp.overlay.login", true)]
	{
		pane.frame(json!([["set", "ask", {"role": role}]]));
		for _ in 0..3 {
			pane.sync();
			pane.pass(1000.0);
		}
		let ui = &pane.app.ui;
		let marked = ui.has_class(pane.only("[data-id='ask']"), "ph-fit");
		let short = ui.query_all(".sf-dock.ph-short").expect("a selector").len() == 1;
		assert_eq!((marked, short), (form, form), "{role}");
	}
	assert!(
		pane
			.app
			.ui
			.has_class(pane.only("[data-id='field']"), "ph-field")
	);
}

/// Over a keyboard, large text leaves a docked sheet no room for its parts:
/// it scrolls as a whole, and says so like what scrolls inside it.
#[test]
fn a_sheet_that_scrolls_as_a_whole_says_so() {
	let title = "Which host loses its releases?";
	let lines: Vec<String> = (0..20).map(|i| format!("rm -rf /srv/part-{i}")).collect();
	let command = lines.join("\n");
	let text = |id: &str, role: &str, text: &str| json!({"id": id, "k": "text", "p": {"role": role, "text": text, "wrap": "word"}});
	let answers = json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
		button("acts/cancel", "Cancel"), button("acts/submit", "Submit")
	]});
	let options = |role: &str| {
		json!({"id": "opts", "k": "list", "p": {"role": role}, "c": [
			{"id": "y", "k": "item", "p": {"label": "Only this time"}},
			{"id": "n", "k": "item", "p": {"label": "Always on this host"}}
		]})
	};
	let head = json!({"id": "head", "k": "col", "p": {"role": "omp.hook-select.head"}, "c": [
		text("title", "omp.hook-select.title", title), text("detail", "omp.hook-select.detail", &command)
	]});
	let sheets = [
		(
			"omp.overlay.hook-input",
			json!([
				{"id": "head", "k": "col", "p": {"role": "omp.hook-input.head", "gap": "xs"}, "c": [
					{"id": "line", "k": "row", "p": {"gap": "md"}, "c": [
						text("title", "omp.hook-input.title", title)
					]},
					text("detail", "omp.hook-input.detail", &command)
				]},
				{"id": "field", "k": "col", "p": {"role": "omp.hook-input.field"}, "c": [
					{"id": "input", "k": "input", "p": {"text": "", "cursor": 0, "placeholder": "host"}}
				]},
				answers
			]),
		),
		(
			"omp.approval",
			json!([
				{"id": "term", "k": "col", "p": {"role": "omp.approval.term"}, "c": [
					{"id": "code", "k": "list", "p": {"role": "omp.approval.code", "max": {"lines": 8}}, "c": [
						{"id": "cmd", "k": "text", "p": {"text": command, "wrap": "word"}}
					]}
				]},
				options("omp.approval.choices"),
				answers
			]),
		),
		(
			"omp.overlay.hook-select",
			json!([
				head,
				options("omp.hook-select.options"),
				{"id": "field", "k": "row", "p": {"role": "omp.hook-select.field"}, "c": [
					{"id": "input", "k": "input", "p": {"text": "", "cursor": 0, "placeholder": "other"}}
				]},
				answers
			]),
		),
		("omp.overlay.hook-confirm", json!([head, answers])),
	];
	for ((role, parts), chat) in sheets
		.iter()
		.flat_map(|sheet| [Chat::Reader, Chat::Console, Chat::Spine].map(|chat| (sheet, chat)))
	{
		let (role, sheet) =
			(*role, json!({"id": "ask", "k": "col", "p": {"role": role}, "c": parts}));
		// Down to where the parts of each run out of room.
		let mut whole = 0;
		for height in [315.0, 260.0, 200.0] {
			let mut pane = Pane::consent(320.0, height);
			pane.ui_font = 20.0;
			pane.chat = chat;
			pane.docked(&sheet);
			let el = pane.only(&format!("[data-role='{role}']"));
			let end = pane.app.ui.max_scroll(el)[1];
			println!("{role} at {height}, {chat:?}: {end} more");
			if pane.app.ui.user_scrollable(el)[1] && end > 1.0 {
				whole += 1;
				assert!(pane.marked(el), "{role} at {height} hides that it goes on");
				let view = pane.app.ui.rect_now(el).raw();
				assert!(pane.drawn_at(el, view.y + view.h - 0.5) < 0.1, "{role} at {height} fades");
				pane.app.ui.set_scroll(el, 0.0, end);
				pane.pass(100.0);
				assert!(pane.drawn_at(el, view.y + view.h - 0.5) > 0.99, "{role}: its end is drawn");
			}
			if role == "omp.overlay.hook-input" && height > 300.0 {
				assert_eq!(whole, 1, "the prompt scrolls as a whole");
			}
		}
		// The other styles set smaller parts, which may fit even there.
		assert!(whole > 0 || chat != Chat::Reader, "{role} never scrolls as a whole");
	}
}

/// A long preview over omp's own question gives way to its answers: as the
/// sheet opens, one shows whole over the fade, and some of the preview too.
#[test]
fn a_long_preview_leaves_an_answer_whole() {
	let lines: Vec<String> = (0..25)
		.map(|i| format!("    release.part({i}).drop();"))
		.collect();
	let preview = format!("```rust\n{}\n```", lines.join("\n"));
	for (width, height, font, answers, later) in [
		(390.0, 844.0, 13.0, 3, false),
		(390.0, 844.0, 13.0, 8, true),
		(390.0, 844.0, 20.0, 2, true),
		(320.0, 568.0, 13.0, 2, true),
		(320.0, 568.0, 13.0, 8, true),
		(320.0, 568.0, 20.0, 3, false),
		(320.0, 568.0, 20.0, 8, false),
	] {
		let name = format!("{answers} answers at {width}x{height}, text {font}, Later {later}");
		// Later goes to the head, over the question.
		let mut buttons = vec![button("skip", "Skip"), button("submit", "Submit")];
		if later {
			buttons.insert(0, button("actions/hide", "Hide"));
		}
		let mut pane = Pane::consent(width, height);
		pane.ui_font = font;
		let ui = &mut pane.app.ui;
		let dock = ui.children(ui.body())[1];
		ui.set_style(dock, DOCK.to_owned());
		let options: Vec<_> = (0..answers)
			.map(|i| {
				json!({"id": format!("o{i}"), "k": "item", "p": {
					"role": "omp.ask.option", "label": format!("Drop part {i}"), "detail": "Its backup stays"
				}})
			})
			.collect();
		pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
			{"id": "composer", "k": "col", "c": [
				{"id": "ask", "k": "col", "p": {"role": "omp.editor.ask"}, "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Which one goes?"}},
					{"id": "pre", "k": "md", "p": {"role": "omp.ask.preview", "text": preview}},
					{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": options},
					{"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": buttons}
				]}
			]}
		]}]]));
		pane.sync();
		pane.sync();
		pane.pass(1000.0);
		let ui = &pane.app.ui;
		let at = |id: &str| ui.rect_now(pane.only(&format!("[data-id='{id}']"))).raw();
		let (ask, list, first) = (at("ask"), at("opts"), at("o0"));
		assert!(
			first.y >= list.y - 0.5 && first.y + first.h <= list.y + list.h + 0.5,
			"{name}: the first answer at {first:?} is cut by {list:?}"
		);
		let middle = pane.drawn_at(pane.only("[data-id='opts']"), first.y + first.h / 2.0);
		assert!(middle > 0.95, "{name}: the first answer fades to {middle}");
		assert!(at("pre").h >= 40.0, "{name}: the preview shows: {:?}", at("pre"));
		assert!(at("q").h >= 20.0, "{name}: the question shows: {:?}", at("q"));
		let foot = at("acts");
		assert!(foot.y + foot.h <= ask.y + ask.h + 0.5, "{name}: {foot:?} runs out of {ask:?}");
	}
}

/// The room a preview and several answers take in omp's own question comes and
/// goes with them while the sheet is open.
#[test]
fn an_open_questions_room_follows_its_preview_and_its_answers() {
	let option = |i: usize| {
		json!({"id": format!("o{i}"), "k": "item", "p": {
			"role": "omp.ask.option", "label": format!("Drop part {i}")
		}})
	};
	let mut pane = Pane::consent(320.0, 568.0);
	pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
		{"id": "composer", "k": "col", "c": [
			{"id": "ask", "k": "col", "p": {"role": "omp.editor.ask"}, "c": [
				{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": "Which one goes?"}},
				{"id": "opts", "k": "list", "p": {"role": "omp.ask.options"}, "c": [option(0)]}
			]}
		]}
	]}]]));
	let preview = json!({"id": "pre", "k": "md", "p": {
		"role": "omp.ask.preview", "text": "Its backup stays."
	}});
	for (ops, expected) in [
		(json!([]), (false, false)),
		(json!([["add", "o1", "opts", null, option(1)]]), (false, true)),
		(json!([["add", "pre", "ask", "opts", preview]]), (true, true)),
		(json!([["del", "o1"]]), (true, false)),
		(json!([["del", "pre"]]), (false, false)),
	] {
		pane.frame(ops);
		pane.sync();
		pane.sync();
		pane.pass(1000.0);
		let ui = &pane.app.ui;
		let (ask, list) = (pane.only("[data-id='ask']"), pane.only("[data-id='opts']"));
		let px = |el, property| ui.node(el).style().computed.px(property, 0.0);
		// 80vh with a preview, else 60vh; 104px or 70vh - 264px with several.
		let room =
			(px(ask, Property::MaxHeight) > 568.0 * 0.7, px(list, Property::MinHeight) > 100.0);
		assert_eq!(room, expected, "{:?}", ui.text_content(ask));
		let marks = (ui.has_class(ask, "ph-preview"), ui.has_class(list, "ph-several"));
		assert_eq!(marks, expected, "{:?}", ui.text_content(ask));
	}
}

/// What a selector shows beside its question and its options keeps its lines
/// under a long question: the search typed, and a slider's caption, tabs and
/// detail.
#[test]
fn a_long_question_leaves_the_search_and_the_slider_whole() {
	let lines: Vec<String> = (0..60).map(|i| format!("/srv/releases/part-{i}")).collect();
	let detail = lines.join("\n");
	let options: Vec<_> = (0..14)
		.map(|i| json!({"id": format!("o{i}"), "k": "item", "p": {"label": format!("Host {i}")}}))
		.collect();
	let text = |id: &str, text: &str| json!({"id": id, "k": "text", "p": {"spans": [{"t": text}], "wrap": "word"}});
	let sheet = |detail: &str| {
		json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
			{"id": "head", "k": "col", "p": {"role": "omp.hook-select.head"}, "c": [
				{"id": "title", "k": "text", "p": {
					"role": "omp.hook-select.title", "text": "Which host?", "wrap": "word"
				}},
				{"id": "detail", "k": "text", "p": {
					"role": "omp.hook-select.detail", "text": detail, "wrap": "word"
				}}
			]},
			text("caption", "Effort"),
			{"id": "slider", "k": "tabs", "p": {"active": "0", "items": [
				{"id": "0", "label": "Low"}, {"id": "1", "label": "Medium"}, {"id": "2", "label": "High"}
			]}},
			text("about", "Answers at once"),
			{"id": "opts", "k": "list", "p": {
				"role": "omp.hook-select.options", "max": {"lines": 12}, "selected": "o0"
			}, "c": options},
			{"id": "search", "k": "text", "p": {
				"spans": [{"t": "Search: "}, {"t": "host"}], "wrap": "none"
			}}
		]})
	};
	for (width, height, font) in
		[(390.0, 844.0, 13.0), (390.0, 844.0, 20.0), (320.0, 568.0, 13.0), (320.0, 568.0, 20.0)]
	{
		let ids = ["caption", "slider", "about", "search"];
		let tall = |detail: &str| {
			let mut pane = Pane::consent(width, height);
			pane.ui_font = font;
			pane.docked(&sheet(detail));
			let rects = ids.map(|id| {
				let el = pane.only(&format!("[data-id='{id}']"));
				(pane.app.ui.rect_now(el).raw().h, pane.shows(el))
			});
			let row = pane.only("[data-id='o0']");
			let list = pane.only("[data-id='opts']");
			let row = pane.app.ui.rect_now(row).raw();
			let drawn = pane.drawn_at(list, row.y + row.h / 2.0);
			(rects, row, pane.app.ui.rect_now(list).raw(), drawn)
		};
		let name = format!("{width}x{height}, text {font}");
		let (short, ..) = tall("One of them.");
		let (long, row, list, drawn) = tall(&detail);
		for ((id, (whole, _)), (kept, shows)) in ids.iter().zip(short).zip(long) {
			assert!((kept - whole).abs() < 0.5, "{name}: {id} shrank from {whole} to {kept}");
			assert!(shows >= whole - 1.0, "{name}: {id} shows {shows} of {whole}");
		}
		assert!(
			row.h > 10.0 && row.y + row.h <= list.y + list.h + 0.5,
			"{name}: the first option at {row:?} is cut by {list:?}"
		);
		assert!(drawn > 0.95, "{name}: the first option fades to {drawn}");
	}
}

/// The answers of a timed question scroll in a list of their own; the one
/// highlighted shows clear of the fade that says more follow.
#[test]
fn a_timed_questions_highlighted_answer_shows_clear_of_the_fade() {
	let mut pane = Pane::consent(390.0, 844.0);
	let items: Vec<_> = (0..6)
		.map(|i| {
			json!({"id": i.to_string(), "k": "item", "p": {
				"label": "Delete every release older than a week from the build host",
				"detail": "Its backups on the other machines stay until the next cleanup"
			}})
		})
		.collect();
	pane.docked(&json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
		{"id": "opts", "k": "list", "p": {
			"role": "omp.hook-select.options", "max": {"lines": 12}, "selected": "0"
		}, "c": items}
	]}));
	let list = pane.only("[data-role='omp.hook-select.options'] > .sf-list-scroll");
	assert!(pane.app.ui.max_scroll(list)[1] > 20.0, "more than fits");
	for next in 1..6 {
		pane.sets("opts", json!({"selected": next.to_string()}));
		pane.sync();
		let ui = &pane.app.ui;
		let view = ui.rect_now(list).raw();
		let row = ui.rect_now(pane.only(".sf-item.sel")).raw();
		let fade = if ui.max_scroll(list)[1] - ui.node(list).scroll[1] > 0.5 {
			FADE
		} else {
			0.0
		};
		assert!(
			row.y >= view.y - 0.5 && row.y + row.h <= view.y + view.h - fade + 0.5,
			"answer {next} at {row:?} is not clear in {view:?}"
		);
	}
}

/// A panel to browse asks nothing: its title keeps one line and its controls
/// their size, so its output's header stays as tall when a step is pinned.
#[test]
fn a_panel_that_asks_nothing_keeps_its_head_and_controls() {
	let mut pane = Pane::consent(390.0, 844.0);
	let title = "cargo build of every crate in the workspace and its tests on each platform";
	pane.layered(&json!({"id": "jobs", "k": "overlay", "p": {
		"role": "omp.overlay.jobs", "head": title
	}, "c": [
		{"id": "out", "k": "col", "p": {"role": "omp.jobs.out"}, "c": [
			{"id": "source", "k": "row", "p": {"role": "omp.jobs.source", "align": "center"}, "c": [
				{"id": "follow", "k": "text", "p": {
					"role": "omp.jobs.follow", "text": "Following", "wrap": "none"
				}}
			]}
		]}
	]}));
	let tall = |pane: &Pane, part: &str| pane.app.ui.rect_now(pane.only(part)).raw().h;
	let source = "[data-role='omp.jobs.source']";
	let following = tall(&pane, source);
	pane.frame(json!([
		["del", "follow"],
		["add", "live", "source", null, {"id": "live", "k": "button", "p": {
			"role": "omp.app.qbtn", "variant": "quiet", "size": "sm", "text": "Follow live"
		}}]
	]));
	pane.sync();
	pane.pass(1000.0);
	let pinned = tall(&pane, source);
	assert!((pinned - following).abs() < 0.5, "{following} grew to {pinned}");
	assert!(tall(&pane, ".sf-ov-title") < 30.0, "the title keeps one line");

	// A call's panel lies where a question over the composer does.
	let mut pane = Pane::consent(390.0, 844.0);
	pane.docked(&json!({"id": "live", "k": "card", "p": {"role": "omp.app.live"}, "c": [
		{"id": "acts", "k": "row", "p": {"role": "omp.actions", "align": "center"}, "c": [
			{"id": "phase", "k": "row", "p": {"role": "omp.app.live.phase", "align": "center"}, "c": [
				{"id": "says", "k": "text", "p": {"text": "listening"}}
			]},
			{"id": "voice", "k": "button", "p": {
				"role": "omp.app.qbtn", "text": "realtime-voice-preview-with-a-long-name ".repeat(3).trim()
			}},
			{"id": "controls", "k": "row", "p": {"role": "omp.app.live.controls"}, "c": [
				{"id": "mute", "k": "button", "p": {"role": "omp.btn", "text": "Mute"}},
				{"id": "end", "k": "button", "p": {"role": "omp.btn", "text": "End call"}}
			]}
		]}
	]}));
	for id in ["voice", "mute", "end"] {
		let h = tall(&pane, &format!("[data-id='{id}']"));
		assert!(h < 36.0, "{id} keeps its one line, not {h}");
	}
	let ui = &pane.app.ui;
	let phase = ui.rect_now(pane.only("[data-id='phase']")).raw();
	let voice = ui.rect_now(pane.only("[data-id='voice']")).raw();
	assert!(
		voice.x >= phase.x + phase.w && voice.y < phase.y + phase.h && phase.y < voice.y + voice.h,
		"{voice:?} stands beside {phase:?}"
	);
	assert!(!pane.whole(pane.only("[data-id='voice']")), "its long name is cut short");
}

impl Pane {
	/// How much of what scroller `el` draws shows at window height `y`
	/// (0 to 1), where it fades.
	fn drawn_at(&self, el: NodeId, y: f32) -> f32 {
		let ui = &self.app.ui;
		let view = ui.rect_now(el).raw();
		let style = &ui.node(el).style().computed;
		let css::Value::Images(images) = style.get(Property::MaskImage) else {
			return 1.0;
		};
		let [css::Image::Linear(fade)] = &images[..] else {
			return 1.0;
		};
		let lengths = style.length_context(ui.box_size(el).h);
		let stops: Vec<(f32, f32)> = fade
			.stops
			.iter()
			.map(|s| {
				let at = s
					.position
					.as_ref()
					.map_or(lengths.percent_base, |p| p.resolve(&lengths));
				(view.y + at, s.color.a())
			})
			.collect();
		let next = stops.iter().position(|s| s.0 > y);
		match next {
			Some(0) => stops[0].1,
			Some(i) => {
				let ((from, a), (to, b)) = (stops[i - 1], stops[i]);
				(b - a).mul_add((y - from) / (to - from), a)
			},
			None => stops[stops.len() - 1].1,
		}
	}
}

/// The Add MCP server wizard keeps its buttons at the sheet's lower edge:
/// while more follows, what scrolls fades over them, never the buttons, and
/// a choice brought into view rests clear of both.
#[test]
fn a_sheets_buttons_stay_drawn_while_its_content_fades_over_them() {
	for font in [13.0, 20.0] {
		let mut pane = Pane::consent(320.0, 420.0);
		pane.ui_font = font;
		let choices: Vec<_> = (0..8)
			.map(
				|i| json!({"id": format!("c{i}"), "k": "item", "p": {"label": format!("Server {i}")}}),
			)
			.collect();
		pane.layered(&json!({"id": "ask", "k": "overlay", "p": {
			"role": "omp.overlay.mcpAdd", "head": "Add MCP server", "size": "md", "modal": true
		}, "c": [{"id": "step", "k": "col", "p": {"gap": "lg"}, "c": [
			{"id": "lead", "k": "text", "p": {"role": "omp.mcpAdd.lead", "wrap": "word", "text": LONG_ANSWER}},
			{"id": "choices", "k": "list", "p": {"role": "omp.mcpAdd.choices", "selected": "c0"}, "c": choices},
			{"id": "acts", "k": "row", "p": {"role": "omp.actions", "align": "center"}, "c": [
				button("cancel", "Cancel"),
				{"id": "next", "k": "row", "p": {"role": "omp.btn", "tone": "accent"}, "c": [
					{"id": "next.label", "k": "text", "p": {"text": "Continue"}}
				]}
			]}
		]}]}));
		let body = pane.only(".sf-ov-body");
		let end = pane.app.ui.max_scroll(body)[1];
		assert!(end > 100.0, "it goes on: {end}");
		for at in [0.0, end / 2.0, end] {
			pane.app.ui.set_scroll(body, 0.0, at);
			pane.pass(100.0);
			let ui = &pane.app.ui;
			let view = ui.rect_now(body).raw();
			let foot = ui.rect_now(pane.only("[data-role='omp.actions']")).raw();
			assert!((foot.y + foot.h - view.y - view.h).abs() < 1.0, "{foot:?} ends {view:?}");
			for part in ["[data-id='cancel']", "[data-id='next']"] {
				let r = ui.rect_now(pane.only(part)).raw();
				for y in [r.y + 0.5, r.y + r.h / 2.0, r.y + r.h - 0.5] {
					let drawn = pane.drawn_at(body, y);
					assert!(drawn > 0.99, "{part} fades to {drawn} at {y} of {r:?}, scrolled {at}");
				}
			}
			let over = pane.drawn_at(body, foot.y - 2.0);
			assert_eq!(over < 0.2, at < end, "over the buttons {over} shows, scrolled {at} of {end}");
		}
		pane.app.ui.set_scroll(body, 0.0, 0.0);
		for next in 1..8 {
			pane.frame(json!([["reveal", format!("c{next}"), "nearest"]]));
			pane.sync();
			pane.pass(100.0);
			let row = pane.only(&format!("[data-id='c{next}']"));
			let r = pane.app.ui.rect_now(row).raw();
			let drawn = pane.drawn_at(body, r.y + r.h - 0.5);
			assert!(drawn > 0.95, "choice {next} at {r:?} fades to {drawn}");
			let foot = pane
				.app
				.ui
				.rect_now(pane.only("[data-role='omp.actions']"))
				.raw();
			assert!(r.y + r.h <= foot.y + 0.5, "choice {next} at {r:?} is under {foot:?}");
		}
	}
}

/// An answer omp brings into view rests clear of the fade in every sheet
/// whose answers scroll, whether or not the list caps its own height; one
/// too tall for that still shows whole where it fits.
#[test]
fn an_answer_brought_into_view_shows_clear_of_the_fade() {
	let question = "Which releases go from the build host? ".repeat(8);
	let sheets = [
		("omp.editor.ask", "omp.ask.options", Value::Null),
		("omp.editor.ask", "omp.ask.options", json!({"lines": 12})),
		("omp.overlay.ask", "omp.ask.options", Value::Null),
		("omp.overlay.hook-select", "omp.hook-select.options", Value::Null),
		("omp.overlay.hook-select", "omp.hook-select.options", json!({"lines": 12})),
	];
	for ((role, list, max), (width, height)) in sheets
		.iter()
		.flat_map(|sheet| [(390.0, 700.0), (320.0, 568.0)].map(|size| (sheet, size)))
	{
		let mut pane = Pane::consent(width, height);
		let answers: Vec<_> = (0..8)
			.map(|i| {
				json!({"id": format!("o{i}"), "k": "item", "p": {
					"role": "omp.ask.option",
					"label": "Delete every release older than a week from the build host",
					"detail": "Its backups on the other machines stay until the next cleanup"
				}})
			})
			.collect();
		let parts = json!([
			{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": question}},
			{"id": "opts", "k": "list", "p": {"role": list, "max": max, "selected": "o0"}, "c": answers}
		]);
		let acts = json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
			button("cancel", "Cancel"), button("submit", "Submit")
		]});
		let kids = if *role == "omp.overlay.ask" {
			json!([{"id": "form", "k": "col", "p": {"role": "omp.ask.form"}, "c": parts}, acts])
		} else {
			json!([parts[0], parts[1], acts])
		};
		let ask = json!({"id": "ask", "k": "col", "p": {"role": role}, "c": kids});
		if *role == "omp.editor.ask" {
			let ui = &mut pane.app.ui;
			let dock = ui.children(ui.body())[1];
			ui.set_style(dock, DOCK.to_owned());
			pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
				{"id": "composer", "k": "col", "c": [ask]}
			]}]]));
			pane.sync();
			pane.sync();
			pane.pass(1000.0);
		} else {
			pane.docked(&ask);
		}
		let mut faded = 0;
		for next in (1..8).chain((0..7).rev()) {
			let id = format!("o{next}");
			pane.frame(json!([["set", "opts", {"selected": id}], ["reveal", id, "nearest"]]));
			pane.sync();
			pane.pass(100.0);
			let ui = &pane.app.ui;
			let row = pane.only(&format!("[data-id='{id}']"));
			let r = ui.rect_now(row).raw();
			for scroller in ui.inclusive_ancestors(row).skip(1) {
				if !ui.user_scrollable(scroller)[1] || ui.max_scroll(scroller)[1] < 1.0 {
					continue;
				}
				let view = ui.rect_now(scroller).raw();
				// Within the whole pixel a scroll offset paints on.
				assert!(
					r.y >= view.y - 1.0 && r.y + r.h <= view.y + view.h + 1.0,
					"{role}: {id} at {r:?} is cut by {view:?}"
				);
				let drawn = pane.drawn_at(scroller, r.y + r.h - 0.5);
				assert!(
					drawn > 0.95 || r.h + FADE > view.h,
					"{role}, max {max}: {id} at {r:?} fades to {drawn} in {view:?}"
				);
				faded += usize::from(pane.drawn_at(scroller, view.y + view.h - 0.5) < 0.1);
			}
		}
		assert!(faded > 0, "{role}, max {max}: the answers go on under a fade");
	}
}

/// omp's console and its panels to read show a program's cells as they are,
/// blank braille cells of graphs and spinners too, as does output a picker
/// previews; every sheet that asks marks what its text hides.
#[test]
fn a_console_keeps_its_blank_cells_where_a_question_marks_them() {
	let graph = "\u{2880}\u{2800}\u{28ff} build";
	let layer = || {
		let mut pane = Pane::new();
		pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
		pane
	};
	let marks = |pane: &Pane, drawn: &str| {
		let style = &pane.app.ui.node(pane.only(drawn)).style().computed;
		style.keyword(Property::StencilHiddenText) == Some(css::Keyword::Mark)
	};
	for phone in [false, true] {
		for (role, asks) in [
			("omp.overlay.console", false),
			("omp.overlay.jobs", false),
			("omp.overlay.ask", true),
			("omp.overlay.permission", true),
			("omp.overlay.hook-select", true),
			("omp.overlay.alert", true),
			("omp.overlay.form", true),
			("omp.overlay.login", true),
			("omp.overlay.mcpAdd", true),
			("omp.overlay.planReview", true),
			("omp.overlay.planSave", true),
			("omp.overlay.linkBrowser", true),
			("omp.overlay.approval", true),
			("omp.dialog.move", true),
			// A kind of question Tern does not know yet.
			("omp.overlay.somethingNew", true),
		] {
			let mut pane = if phone {
				Pane::consent(390.0, 844.0)
			} else {
				layer()
			};
			let (kind, drawn) = if asks {
				("text", "[data-id='out']")
			} else {
				("ansi", ".tv-mini-rows")
			};
			// The role of these is on the card in their sheet.
			let (sheet, view, held) = if ["omp.dialog.move", "omp.overlay.linkBrowser"].contains(&role)
			{
				(Value::Null, json!(role), "card")
			} else {
				(json!(role), Value::Null, "col")
			};
			pane.layered(&json!({"id": "sheet", "k": "overlay", "p": {
				"role": sheet, "size": "lg", "modal": true, "aria": "Sheet"
			}, "c": [{"id": "view", "k": held, "p": {"role": view}, "c": [
				{"id": "out", "k": kind, "p": {"text": graph}}
			]}]}));
			assert_eq!(marks(&pane, drawn), asks, "{role}, phone {phone}");
			// What asks is also what wraps on a phone; a plan has a layout of its
			// own.
			let wraps = pane.app.ui.has_class(pane.only(".sf-overlay"), "ph-asks");
			let own = role == "omp.overlay.planReview";
			assert_eq!(wraps, asks && phone && !own, "{role} wraps, phone {phone}");
		}
		let mut pane = if phone {
			Pane::consent(390.0, 844.0)
		} else {
			layer()
		};
		pane.layered(&json!({"id": "pick", "k": "picker", "p": {
			"title": "Runs", "noun": "runs", "size": "lg", "layout": "rows", "preview": "side",
			"selected": "0", "items": [{"id": "0", "label": graph}]
		}, "c": [{"id": "out", "k": "ansi", "p": {"text": graph}}]}));
		assert!(!marks(&pane, ".sf-picker"), "a list to browse, phone {phone}");
		assert!(!marks(&pane, ".tv-mini-rows"), "the output it previews, phone {phone}");
	}
}

/// A list to browse shows its rows as they were sent, also to a screen reader,
/// but for the deletion it confirms; a question marks what hides in its
/// answers, also with a search.
#[test]
fn a_list_to_browse_marks_only_what_it_confirms() {
	for phone in [false, true] {
		for (more, asks) in [
			(json!({"title": "Sessions", "noun": "sessions", "icon": "history"}), false),
			(json!({"title": "Models", "noun": "models", "icon": "cpu"}), false),
			(json!({"title": "Theme", "noun": "themes", "icon": "ink"}), false),
			(json!({"title": "Sessions", "noun": "sessions", "size": "lg"}), false),
			(json!({"title": "Delete which?", "noun": "sessions"}), true),
		] {
			let mut pane = if phone {
				Pane::consent(390.0, 844.0)
			} else {
				let mut pane = Pane::new();
				pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
				pane
			};
			let mut props = json!({
				"size": "md", "layout": "rows", "preview": "none", "query": "", "selected": "0",
				"items": [{"id": "0", "label": "Other"}, {"id": "1", "label": "fix\u{200b}build"}],
				"confirm": {"text": "Delete fix\u{200b}build?"}
			});
			for (key, value) in more.as_object().expect("an object") {
				props[key] = value.clone();
			}
			pane.layered(&json!({"id": "pick", "k": "picker", "p": props}));
			let said = if asks {
				"fix<U+200B>build"
			} else {
				"fix\u{200b}build"
			};
			// The strip covers the selected row.
			let row = pane.spoken(pane.only(".pk-row[data-pk='row']:not(.sel)"));
			assert_eq!(row, said, "{more}, phone {phone}");
			for (part, marks) in [(".pk-row:not(.sel) .pk-label", asks), (".pk-ct", true)] {
				let drawn = pane.drawn(pane.only(part));
				let hidden = drawn
					.iter()
					.find(|d| d.0 == "\u{200b}")
					.expect("sent whole");
				assert_eq!(hidden.2 > 1.0, marks, "{part}, {more}, phone {phone}: {drawn:?}");
			}
		}
	}
}

impl Pane {
	/// A pane, a phone's or a desktop's, reviewing plan `text`.
	fn reviewing(phone: bool, text: &str) -> Self {
		let mut pane = if phone {
			Self::consent(390.0, 844.0)
		} else {
			let mut pane = Self::new();
			pane.frame(json!([["add", "layer", "s1", null, {"id": "layer", "k": "col"}]]));
			pane
		};
		pane.layered(&json!({"id": "sheet", "k": "overlay", "p": {
			"role": "omp.overlay.planReview", "size": "lg", "modal": true, "aria": "Plan"
		}, "c": [{"id": "body", "k": "col", "p": {"role": "omp.plan.body"}, "c": [
			{"id": "doc", "k": "doc", "p": {"role": "omp.plan.doc", "text": text, "edit": true}}
		]}]}));
		pane
	}

	/// How many zero-width spaces of the plan draw as markers.
	fn plan_markers(&self) -> usize {
		let drawn = self.drawn(self.only(".sf-doc-text"));
		drawn
			.iter()
			.filter(|(c, _, w)| c == "\u{200b}" && *w > 1.0)
			.count()
	}
}

/// The editor ends an empty line, and one ending in an image, in a zero-width
/// space of its own. A plan does not hold it, so it shows no marker; those the
/// plan holds do.
#[test]
fn a_plan_marks_its_own_hidden_text_and_not_the_editors() {
	let plan = "# Plan\n\n| Step | Owner |\n| --- | --- |\n| Build |  |\n\n- one\n-\n- \
	            three\n\nSee ![shot](shot.png)\n\nDone";
	for phone in [false, true] {
		let pane = Pane::reviewing(phone, plan);
		let text = pane.app.ui.text_content(pane.only(".sf-doc-text"));
		assert!(text.matches('\u{200b}').count() >= 3, "a cell, an item, an image: {text:?}");
		assert_eq!(pane.plan_markers(), 0, "phone {phone}");
		let pane = Pane::reviewing(phone, &plan.replace("Done", "Do\u{200b}ne"));
		assert_eq!(pane.plan_markers(), 1, "the plan's own, phone {phone}");
	}
}

/// Enter at the end of a paragraph of a plan opens an empty line without a
/// marker, the caret at its start.
#[test]
fn a_new_line_in_a_plan_shows_no_marker_and_takes_the_caret() {
	for phone in [false, true] {
		let mut pane = Pane::reviewing(phone, "Hello world");
		let text = pane.only(".sf-doc-text");
		let at = pane.app.ui.rect(text).raw().origin() + Vec2::new(2.0, 6.0);
		for clicks in [1, 2] {
			pane.press(at, clicks);
			pane.release(at);
		}
		let to_end = EditCommand::MoveDocEnd { extend: false };
		pane.app.ui.handle_input(InputEvent::Command(to_end));
		pane.key(Key::Enter);
		pane.sync();
		pane.pass(100.0);
		assert_eq!(pane.plan_markers(), 0, "phone {phone}");
		let lines = pane.app.ui.query_all(".sf-doc-text p").expect("a selector");
		let [first, new] = lines[..] else {
			panic!("two paragraphs, phone {phone}: {lines:?}");
		};
		let caret = pane.app.ui.rect(pane.only(".sf-doc-caret")).raw();
		let (first, new) = (pane.app.ui.rect(first).raw(), pane.app.ui.rect(new).raw());
		assert!((caret.x - new.x).abs() < 2.0, "phone {phone}: {caret:?} in {new:?}");
		assert!(caret.y >= first.bottom(), "phone {phone}: {caret:?} under {first:?}");
		assert!(caret.bottom() <= new.bottom() + 2.0, "phone {phone}: {caret:?} in {new:?}");
		pane
			.app
			.ui
			.handle_input(InputEvent::Text("Next".to_owned()));
		pane.sync();
		pane.pass(100.0);
		let new = pane.app.ui.query_all(".sf-doc-text p").expect("a selector")[1];
		assert_eq!(pane.app.ui.text_content(new), "Next", "phone {phone}");
	}
}

/// A hook's message and its progress card in the chat ask nothing: their text
/// shows as it is, like that of an extension's message. Its prompts mark it.
#[test]
fn a_hooks_message_keeps_its_blank_cells_where_its_prompt_marks_them() {
	for phone in [false, true] {
		for (role, asks) in [
			("omp.custom", false),
			("omp.hook", false),
			("omp.hook.loader", false),
			("omp.hook-input.head", true),
			("omp.hook-select.head", true),
			("omp.hook-editor.head", true),
		] {
			let mut pane = if phone {
				Pane::consent(390.0, 844.0)
			} else {
				let mut pane = Pane::new();
				pane.main(&[]);
				pane
			};
			pane.frame(json!([["add", "said", "main", null, {
				"id": "said", "k": "card", "p": {"role": role, "head": "Hook"}, "c": [
					{"id": "out", "k": "text", "p": {"text": "\u{2880}\u{2800}\u{28ff} build"}}
				]
			}]]));
			pane.sync();
			let out = pane.only("[data-id='out']");
			let style = &pane.app.ui.node(out).style().computed;
			let marks = style.keyword(Property::StencilHiddenText) == Some(css::Keyword::Mark);
			assert_eq!(marks, asks, "{role}, phone {phone}");
		}
	}
}

impl Pane {
	/// The scrollers under `root` that say they go on, by a bar or a fade.
	fn say_more(&self, root: NodeId) -> Vec<NodeId> {
		let ui = &self.app.ui;
		let (mut all, mut at) = (vec![root], 0);
		while at < all.len() {
			all.extend(ui.children(all[at]).iter().copied());
			at += 1;
		}
		all.retain(|&n| {
			if ui.node(n).is_text() || !ui.rendered(n) {
				return false;
			}
			let mask = ui
				.node(n)
				.style()
				.computed
				.get(Property::MaskImage)
				.to_string();
			let shown = ui
				.node(n)
				.style()
				.computed
				.px_opt(Property::StencilScrollbarShow, 0.0);
			shown.is_some() && (self.marked(n) || mask != "none")
		});
		all
	}

	/// Asserts that whatever says under `root` that it goes on has text out
	/// of sight, not the room under its last line.
	fn says_more_of_text(&self, root: NodeId, name: &str) {
		let ui = &self.app.ui;
		for el in self.say_more(root) {
			let view = ui.rect_now(el).raw();
			let foot = "[data-role='omp.actions']";
			let row = ui
				.query_all(foot)
				.expect("a selector")
				.into_iter()
				.find(|&n| {
					ui.inclusive_ancestors(n).any(|at| at == el)
						&& ui
							.node(n)
							.style()
							.computed
							.is(Property::Position, css::Keyword::Sticky)
				});
			let end = row.map_or(view.y + view.h, |n| ui.rect_now(n).raw().y);
			let (mut under, mut last) = (vec![el], view.y);
			while let Some(n) = under.pop() {
				if Some(n) == row {
					continue;
				}
				under.extend(ui.children(n).iter().copied());
				if ui.node(n).is_text() {
					let text = ui.text_content(n);
					let ends = (TextPos::new(ui, n, 0), TextPos::new(ui, n, text.len()));
					for (_, range, r) in ui.char_rects(ends.0, ends.1) {
						if !text[range].trim().is_empty() {
							last = last.max(r.y + r.h);
						}
					}
				}
			}
			assert!(
				last > end + 1.0,
				"{name}: {:?}.{:?} says it goes on past {end} by {:?}, but its text ends at {last}",
				ui.attr(el, "data-role"),
				ui.attr(el, "class"),
				ui.max_scroll(el)
			);
		}
	}
}

/// A question of two lines never scrolls while its answers do, wherever it is
/// asked, and nothing says that more follows over a rest of a pixel or the
/// room under the last line.
#[test]
fn a_question_that_fits_never_fades() {
	let question = "Which of these should be handled first, and where should the rest of them go?";
	let answers = json!({"id": "acts", "k": "row", "p": {"role": "omp.actions"}, "c": [
		button("skip", "Skip"), button("submit", "Submit")
	]});
	let item = |i: usize| {
		json!({"id": format!("o{i}"), "k": "item", "p": {
			"role": "omp.ask.option", "label": format!("Part {i}"),
			"detail": "Its backup stays until the next cleanup of the build host"
		}})
	};
	let text = |id: &str, role: &str| json!({"id": id, "k": "text", "p": {"role": role, "text": question, "wrap": "word"}});
	let mut overflowing = 0;
	for count in [2, 3, 5, 9] {
		let items: Vec<_> = (0..count).map(item).collect();
		let list = |role: &str| json!({"id": "opts", "k": "list", "p": {"role": role}, "c": items});
		let sheets = [
			(
				"editor",
				json!({"id": "ask", "k": "col", "p": {"role": "omp.editor.ask"}, "c": [
					{"id": "q", "k": "md", "p": {"role": "omp.ask.question", "text": question}},
					list("omp.ask.options"), answers
				]}),
			),
			(
				"dialog",
				json!({"id": "ask", "k": "col", "p": {"role": "omp.overlay.hook-select"}, "c": [
					{"id": "q", "k": "col", "p": {"role": "omp.hook-select.head"}, "c": [
						text("title", "omp.hook-select.title")
					]},
					list("omp.hook-select.options"), answers
				]}),
			),
			(
				"layer",
				json!({"id": "ask", "k": "overlay", "p": {
				"role": "omp.overlay.form", "modal": true, "head": question
			}, "c": [{"id": "form", "k": "col", "c": [list("omp.ask.options"), answers]}]}),
			),
			(
				"layer",
				json!({"id": "ask", "k": "picker", "p": {
					"title": question, "noun": "options", "size": "md", "layout": "rows",
					"preview": "none", "selected": "o0",
					"items": (0..count).map(|i| json!({"id": format!("o{i}"), "label": format!("Part {i}")}))
						.collect::<Vec<_>>(),
					"actions": [{"id": "confirm", "label": "Select", "keys": ["enter"], "primary": true}]
				}}),
			),
		];
		for (place, sheet) in &sheets {
			for (width, height, font) in [
				(390.0, 844.0, 13.0),
				(390.0, 700.0, 13.0),
				(390.0, 611.0, 13.0),
				(320.0, 568.0, 13.0),
				(390.0, 844.0, 20.0),
			] {
				let asks = sheet["p"]["role"].as_str().unwrap_or("a picker");
				let name = format!("{asks}, {count} answers at {width}x{height}, text {font}");
				let mut pane = Pane::consent(width, height);
				pane.ui_font = font;
				match *place {
					"dialog" => pane.docked(sheet),
					"layer" => pane.layered(sheet),
					_ => {
						let ui = &mut pane.app.ui;
						let dock = ui.children(ui.body())[1];
						ui.set_style(dock, DOCK.to_owned());
						pane.frame(json!([["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
							{"id": "composer", "k": "col", "c": [sheet]}
						]}]]));
						pane.sync();
						pane.sync();
						pane.pass(1000.0);
					},
				}
				let title = match (*place, asks) {
					("layer", "a picker") => ".pk-title",
					("layer", _) => ".sf-ov-title",
					_ => "[data-id='q']",
				};
				let ui = &pane.app.ui;
				let title = pane.only(title);
				let tall = ui.scroll_size(title).h;
				println!("{name}: {tall} in {:?}", ui.client_size(title).h);
				if tall < height * 0.24 {
					let more = ui.max_scroll(title)[1];
					assert!(more < 1.0, "{name}: the question scrolls by {more}");
				}
				let root = pane.only(match *place {
					"layer" if asks == "a picker" => ".pk-sheet",
					"layer" => ".sf-ov-card",
					_ => "[data-id='ask']",
				});
				assert!(!pane.say_more(root).contains(&title) || tall >= height * 0.24, "{name}");
				overflowing += pane.say_more(root).len();
				pane.says_more_of_text(root, &name);
			}
		}
	}
	assert!(overflowing > 20, "the answers overflow: {overflowing}");
	// Under a long command the two answers have the least room they get: all
	// they need.
	let command = "rsync -a --delete build/ deploy@build-host:/srv/www/\n".repeat(20);
	let mut pane = Pane::consent(320.0, 568.0);
	pane.question("Allow tool: bash", &command);
	assert!(pane.marked(pane.only(".pk-title")), "the command goes on");
	let rows = pane.only(".pk-scroll");
	assert_eq!(pane.app.ui.max_scroll(rows)[1], 0.0, "two answers fit with their padding");
}
