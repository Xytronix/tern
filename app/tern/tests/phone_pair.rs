//! Pairing a computer from a phone: the confirm card shows all it asks to
//! trust, and a code whose names hide something never gets that far.

use stencil_encoding::base64::{Engine as _, URL_SAFE_NO_PAD};
use stencil_ui::{NodeId, TextPos};
use tern::{
	daemon::remote::pair::{Link, LinkError, SECRET_LEN, sample_host},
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

/// The longest name a code may carry is on screen whole before Pair, in the
/// camera's place; the host key opens to all of it; Cancel looks again.
#[test]
fn the_confirm_card_takes_the_cameras_place_and_cuts_nothing() {
	let mut app = Tern::new(Session::new(Settings::default(), std::env::temp_dir(), true));
	view::phone::Script::Phone(None)
		.run(&mut app)
		.expect("a phone client");
	app.ui.set_viewport(320.0, 568.0, 1.0);
	app.render();
	scan::open(&mut app);
	let camera = app.ui.box_size(node(&app, ".tn-pp-view")).h;
	assert!(down_the_page(&mut app, ".tn-pp-steps") > camera, "the camera leads the page");

	scan::stage_code(&mut app, &format!("maria@{}", "a".repeat(64)), 60).expect("staged");
	assert!(down_the_page(&mut app, ".tn-pp-card") < 60.0, "the card is where the camera was");
	tap(&mut app, ".tn-pp-rows button.ps-row");
	app.ui.update(app.ui.now);
	let card = app.ui.text_content(node(&app, ".tn-pp-card"));
	assert!(card.contains(&sample_host().1), "the whole host key: {card}");
	for el in app
		.ui
		.query_all(".tn-pp-t, .tn-pp-m, .tn-pp-card .ps-val, .tn-pp-note")
		.expect("a selector")
	{
		let room = app.ui.rect_now(el).raw();
		for &n in app.ui.children(el) {
			if !app.ui.node(n).is_text() {
				continue;
			}
			let text = app.ui.text_content(n);
			let ends = (TextPos::new(&app.ui, n, 0), TextPos::new(&app.ui, n, text.len()));
			let seen: String = app
				.ui
				.char_rects(ends.0, ends.1)
				.into_iter()
				.filter(|(.., r)| {
					r.x + r.w <= room.x + room.w + 1.0 && r.y + r.h <= room.y + room.h + 1.0
				})
				.map(|(_, range, _)| text[range].to_owned())
				.collect();
			let ink = |s: &str| s.split_whitespace().collect::<String>();
			assert_eq!(ink(&seen), ink(&text), "nothing is cut");
		}
	}

	tap(&mut app, ".tn-pp-confirm .tn-pp-alt");
	assert!(down_the_page(&mut app, ".tn-pp-steps") > camera, "Cancel brings the scanner back");
	scan::stage_code(&mut app, "you@studio", 60).expect("scanned again");
	let title = app.ui.text_content(node(&app, ".tn-pp-t"));
	assert!(title.contains("studio"), "{title}");
}

/// What the confirm card shows is all a code says: a name or user with
/// characters that hide, reorder or push the rest out of sight is no name.
#[test]
fn names_with_hidden_characters_are_refused() {
	let with = |name: &str, user: &str| {
		let (id, fingerprint) = sample_host();
		let link = Link {
			id,
			fingerprint,
			name: name.into(),
			user: user.into(),
			secret: URL_SAFE_NO_PAD.encode([9; SECRET_LEN]),
			expires: None,
			addrs: Vec::new(),
		};
		Link::parse(&link.to_url()).map(|link| link.name)
	};
	for hidden in [
		'\u{2028}',
		'\u{2029}',
		'\u{a0}',
		'\u{3000}',
		'\u{202e}',
		'\u{2066}',
		'\u{200f}',
		'\u{61c}',
		'\u{200b}',
		'\u{2060}',
		'\u{feff}',
		'\u{ad}',
		'\u{180e}',
		'\u{200c}',
		'\u{200d}',
		'\u{e0041}',
		'\u{e0100}',
		'\u{fe0f}',
	] {
		let text = format!("stu{hidden}dio");
		assert_eq!(with(&text, "can"), Err(LinkError::BadName), "{hidden:?}");
		assert_eq!(with("studio", &text), Err(LinkError::BadUser), "{hidden:?}");
	}
	for name in ["Studio 2", "המחשב שלי", "حاسوبي", "工作站"] {
		assert_eq!(with(name, "can").as_deref(), Ok(name));
	}
}
