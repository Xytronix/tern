//! Links in terminal output with Chinese or Japanese punctuation against them.

use std::path::Path;

use stencil_harness::{Session, Viewport};
use stencil_window::Json;
use tern::view::Tern;

fn run(session: &mut Session<Tern>, line: &str) -> Option<Json> {
	let (result, _) = session.control(line);
	result.unwrap_or_else(|e| panic!("{line}: {e}"))
}

fn boot(dir: &Path, width: f32, height: f32) -> Session<Tern> {
	let mut session = Session::<Tern>::new(Vec::new()).expect("a GPU and a boot");
	let viewport = Viewport { width, height, scale: 2.0 };
	session
		.open("cjk-links", dir.to_path_buf(), viewport, false, "")
		.expect("tern boots");
	session
}

/// Shows `text` alone on the focused pane's top row.
fn show(session: &mut Session<Tern>, dir: &Path, text: &str) {
	let path = dir.join("output.txt");
	std::fs::write(&path, format!("\\e[2J\\e[H{text}")).expect("write terminal output");
	run(session, &format!("feed {:?}", path.to_str().expect("test path")));
	run(session, "wait 300");
}

#[test]
fn the_phone_marks_a_url_up_to_a_chinese_mark() {
	let dir = tempfile::tempdir().expect("output and shots");
	let mut session = boot(dir.path(), 390.0, 844.0);
	run(&mut session, "phone");
	for (text, url) in [
		("见 https://a.example/b。然后", "https://a.example/b"),
		("（http://t.example/c）然后", "http://t.example/c"),
		("https://a.example。b.example/c", "https://a.example。b.example/c"),
		("https://a.example。然后继续", "https://a.example"),
	] {
		show(&mut session, dir.path(), text);
		run(&mut session, "link-hold example");
		let state = run(&mut session, "state").expect("state replies");
		assert_eq!(state["link_preview"]["target"], url, "{text}");
		run(&mut session, "key Escape");
		run(&mut session, "wait 300");
	}
}
