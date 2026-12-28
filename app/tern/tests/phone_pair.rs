//! Pairing a computer from a phone: the confirm card shows all it asks to
//! trust, whatever the names in the code hold.

use stencil_encoding::base64::{Engine as _, URL_SAFE_NO_PAD};
use stencil_ui::{NodeId, TextPos};
use tern::{
	daemon::remote::pair::{Link, SECRET_LEN, sample_host},
	session::Session,
	settings::Settings,
	view::{self, Tern, scan},
};

/// The first element `selector` matches.
fn node(app: &Tern, selector: &str) -> NodeId {
	let found = app.ui.query_all(selector).expect("a selector");
	*found
		.first()
		.unwrap_or_else(|| panic!("nothing matches {selector}"))
}

/// Clicks what `selector` matches.
fn tap(app: &mut Tern, selector: &str) {
	let at = node(app, selector);
	assert!(app.ui.click(at), "{selector} takes the tap");
	let now = app.ui.now;
	stencil_window::update(app, now);
}

/// How far down its page `selector` starts: past the camera's view, or in its
/// place.
fn down_the_page(app: &mut Tern, selector: &str) -> f32 {
	app.ui.update(app.ui.now);
	let top = |selector| app.ui.rect_now(node(app, selector)).raw().y;
	top(selector) - top(".ps-page")
}

/// The phone shell on the smallest phone at text size `font`.
fn phone(font: u16) -> Tern {
	let settings = Settings { ui_font_size: Some(font), ..Settings::default() };
	let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
	view::phone::Script::Phone(None)
		.run(&mut app)
		.expect("a phone client");
	app.ui.set_viewport(320.0, 568.0, 1.0);
	app.render();
	app
}

/// The confirm card for a code of `user` on computer `name`.
fn ask(app: &mut Tern, user: &str, name: &str) {
	scan::stage_code(app, &format!("{user}@{name}"), 60).expect("staged");
	app.ui.update(app.ui.now);
}

/// The text `el` draws: what takes room on a line, inside `el` and the screen.
fn drawn(app: &Tern, el: NodeId) -> String {
	let ui = &app.ui;
	let room = ui.rect_now(el).raw();
	assert!(room.x >= 0.0 && room.x + room.w <= 320.5, "on the screen: {room:?}");
	let mut seen = String::new();
	for &n in ui.children(el) {
		if !ui.node(n).is_text() {
			continue;
		}
		let text = ui.text_content(n);
		let ends = (TextPos::new(ui, n, 0), TextPos::new(ui, n, text.len()));
		for (_, range, r) in ui.char_rects(ends.0, ends.1) {
			let inside = r.x >= room.x - 1.0
				&& r.x + r.w <= room.x + room.w + 1.0
				&& r.y + r.h <= room.y + room.h + 1.0;
			if inside && r.w > 0.0 {
				seen += &text[range];
			}
		}
	}
	seen
}

/// Every name and key on the card draws whole.
fn cuts_nothing(app: &Tern) {
	for el in app
		.ui
		.query_all(".tn-pp-t, .tn-pp-m, .tn-pp-card .ps-val, .tn-pp-note")
		.expect("a selector")
	{
		let ink = |s: &str| s.split_whitespace().collect::<String>();
		assert_eq!(ink(&drawn(app, el)), ink(&app.ui.text_content(el)), "nothing is cut");
	}
}

/// The longest name a code may carry is on screen whole before Pair, in the
/// camera's place; the host key opens to all of it; Cancel looks again.
#[test]
fn the_confirm_card_takes_the_cameras_place_and_cuts_nothing() {
	let mut app = phone(13);
	scan::open(&mut app);
	let camera = app.ui.box_size(node(&app, ".tn-pp-view")).h;
	assert!(down_the_page(&mut app, ".tn-pp-steps") > camera, "the camera leads the page");

	scan::stage_code(&mut app, &format!("maria@{}", "a".repeat(64)), 60).expect("staged");
	assert!(down_the_page(&mut app, ".tn-pp-card") < 60.0, "the card is where the camera was");
	tap(&mut app, ".tn-pp-rows button.ps-row");
	app.ui.update(app.ui.now);
	let card = app.ui.text_content(node(&app, ".tn-pp-card"));
	assert!(card.contains(&sample_host().1), "the whole host key: {card}");
	cuts_nothing(&app);

	tap(&mut app, ".tn-pp-confirm .tn-pp-alt");
	assert!(down_the_page(&mut app, ".tn-pp-steps") > camera, "Cancel brings the scanner back");
	scan::stage_code(&mut app, "you@studio", 60).expect("scanned again");
	let title = app.ui.text_content(node(&app, ".tn-pp-t"));
	assert!(title.contains("studio"), "{title}");
}

/// A code as an older Tern writes it reads back with its exact names, joiners
/// and all, and the question shows what hides in them, at their ends too.
#[test]
fn names_with_hidden_characters_pair_and_show_them() {
	let link = |name: &str, user: &str| {
		let (id, fingerprint) = sample_host();
		Link {
			id,
			fingerprint,
			name: name.into(),
			user: user.into(),
			secret: URL_SAFE_NO_PAD.encode([9; SECRET_LEN]),
			expires: None,
			addrs: Vec::new(),
		}
	};
	let mut app = phone(13);
	for hidden in [
		'\u{2028}',
		'\u{2029}',
		'\u{a0}',
		'\u{3000}',
		'\u{202e}',
		'\u{2066}',
		'\u{200f}',
		'\u{200b}',
		'\u{feff}',
		'\u{ad}',
		'\u{200c}',
		'\u{200d}',
		'\u{e0041}',
		'\u{fe0f}',
	] {
		let mark = format!("<U+{:04X}>", u32::from(hidden));
		for name in [format!("stu{hidden}dio"), format!("{hidden}studio"), format!("studio{hidden}")]
		{
			let code = link(&name, "can");
			assert_eq!(Link::parse(&code.to_url()), Ok(code), "{name:?}");
			ask(&mut app, "can", &name);
			for part in [".tn-pp-t", ".tn-pp-m", ".tn-pp-note"] {
				let seen = drawn(&app, node(&app, part));
				let ink: String = seen.split_whitespace().collect();
				assert!(ink.contains(&name.replace(hidden, &mark)), "{part}: {seen}");
			}
		}
		// White space but a space was never an account's.
		if !hidden.is_whitespace() {
			let user = format!("ca{hidden}n");
			let code = link("studio", &user);
			assert_eq!(Link::parse(&code.to_url()), Ok(code), "{user:?}");
			ask(&mut app, &user, "studio");
			for part in [".tn-pp-m", ".tn-pp-rows .ps-val"] {
				let seen = drawn(&app, node(&app, part));
				assert!(seen.contains(&format!("ca{mark}n")), "{part}: {seen}");
			}
		}
	}

	// The alert off the phone shell asks with the same names.
	let mut app = Tern::new(Session::new(Settings::default(), std::env::temp_dir(), true));
	app.ui.set_viewport(1280.0, 800.0, 1.0);
	let code = link("\u{2028}studio", "ca\u{200d}n  b");
	assert!(view::pair::open_url(&mut app, &code.to_url()));
	let asked = app.ui.text_content(node(&app, ".mdl-layer"));
	assert!(asked.contains("<U+2028>studio"), "{asked}");
	assert!(asked.contains("ca<U+200D>n <U+0020>b"), "{asked}");
}

/// Reading a code never turns its computer's name into another one: what is
/// white space to Unicode is no padding at the name's ends.
#[test]
fn a_name_keeps_what_hides_at_its_ends() {
	let (id, fingerprint) = sample_host();
	for name in ["\u{2028}studio", "studio\u{2028}", "\u{a0}studio\u{3000}"] {
		let code = Link {
			id,
			fingerprint: fingerprint.clone(),
			name: name.into(),
			user: "can".into(),
			secret: URL_SAFE_NO_PAD.encode([9; SECRET_LEN]),
			expires: None,
			addrs: Vec::new(),
		};
		let read = Link::parse(&code.to_url()).map(|link| link.name);
		assert_eq!(read.as_deref(), Ok(name));
	}
}

/// Where each character `el` draws stands, but for spaces: they leave no ink.
fn ink_at(app: &Tern, el: NodeId) -> Vec<(String, [f32; 2])> {
	let ui = &app.ui;
	let from = ui.rect_now(el).raw();
	let text = ui.children(el)[0];
	let said = ui.text_content(text);
	let ends = (TextPos::new(ui, text, 0), TextPos::new(ui, text, said.len()));
	ui.char_rects(ends.0, ends.1)
		.into_iter()
		.filter(|(_, range, _)| !said[range.clone()].trim().is_empty())
		// From the end the row is set against.
		.map(|(_, range, r)| (said[range].to_owned(), [from.x + from.w - r.x, r.y - from.y]))
		.collect()
}

/// Accounts that differ by a space look different, wherever the line wraps.
#[test]
fn an_accounts_spaces_show() {
	let mut app = phone(13);
	for lead in 0..24 {
		let lead = "a".repeat(lead);
		let mut seen = |user: &str| {
			ask(&mut app, user, "studio");
			[".tn-pp-m", ".tn-pp-rows .ps-val"].map(|part| ink_at(&app, node(&app, part)))
		};
		let one = seen(&format!("{lead}Build Team"));
		let two = seen(&format!("{lead}Build  Team"));
		for (one, two) in one.iter().zip(&two) {
			assert_ne!(one, two, "after {lead:?}");
		}
	}
}

/// A line cannot wrap inside a character that many letters or marks join
/// into, nor inside a very wide one: they stay on the card all the same.
#[test]
fn a_character_wider_than_its_line_stays_on_the_card() {
	for font in [13, 20] {
		let mut app = phone(font);
		for wide in ["\u{1100}", "क्", "\u{fdfd}", "a\u{301}\u{302}\u{303}\u{304}"] {
			let chars = wide.chars().count();
			let name = wide.repeat(64 / chars);
			let user = wide.repeat(64 / wide.len());
			ask(&mut app, &user, &name);
			cuts_nothing(&app);
		}
	}
}
