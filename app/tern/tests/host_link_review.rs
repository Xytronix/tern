//! Ask agent in a review of a repository on a host whose link is lost: nothing
//! waits for the agent, and what was written stays to be asked again.

use stencil_git::{fixture, repos::Place};
use stencil_harness::{Session, Viewport};
use stencil_math::Vec2;
use stencil_ui::{InputEvent, Modifiers, Pointer, PointerButton};
use tern::view::Tern;

const QUESTION: &str = "Why this change?";
const LOST: &str = "remote state devbox reconnecting in 60 the network went away";
const BACK: &str = "remote state devbox connected";

fn run(session: &mut Session<Tern>, line: &str) {
	let (result, _) = session.control(line);
	result.unwrap_or_else(|e| panic!("{line}: {e}"));
}

/// Clicks `selector`, running `under` between the press and the release.
fn click(session: &mut Session<Tern>, selector: &str, under: &[&str]) {
	let ui = &mut session.app().ui;
	let node = ui.query_all(selector).expect("a selector")[0];
	let Vec2 { x, y } = ui.rect_now(node).raw().center();
	let (button, pointer, mods) = (PointerButton::Primary, Pointer::MOUSE, Modifiers::default());
	ui.handle_input(InputEvent::PointerDown { x, y, button, clicks: 1, pointer, mods });
	run(session, "wait 50");
	for line in under {
		run(session, line);
	}
	let ui = &mut session.app().ui;
	ui.handle_input(InputEvent::PointerUp { x, y, button, pointer, mods });
	run(session, "wait 300");
}

fn shown(session: &mut Session<Tern>, selector: &str) -> usize {
	session
		.app()
		.ui
		.query_all(selector)
		.expect("a selector")
		.len()
}

/// What the agent in pane `pane` echoed.
fn heard(session: &mut Session<Tern>, pane: u64) -> String {
	let app = session.app();
	// The document gives back the terminals it was lent.
	app.render();
	let term = app.session.pane(pane).and_then(|p| p.term.as_ref());
	term.expect("the agent runs").screen().scrollback_text()
}

#[test]
fn ask_agent_waits_for_no_lost_host() {
	check_ask(false);
	check_ask(true);
}

fn check_ask(local: bool) {
	let dir = tempfile::tempdir().expect("a directory");
	let root = fixture::repo(dir.path()).expect("a repository");
	let args = vec![String::from("--dir"), root.to_string_lossy().into_owned()];
	let mut session = Session::<Tern>::new(args).expect("a GPU and a boot");
	let viewport = Viewport { width: 1280.0, height: 800.0, scale: 1.0 };
	session
		.open("host-link-review", dir.path().to_path_buf(), viewport, false, "")
		.expect("tern boots");
	run(&mut session, "ready");
	run(&mut session, "agent-command \"printf '> '; stty -icanon; exec cat >/dev/null\"");
	if !local {
		run(&mut session, "remote loopback can@devbox");
		run(&mut session, "ready");
	}
	for line in ["block agent", "expect \"> \""] {
		run(&mut session, line);
	}
	let app = session.app();
	let agent = app.session.focus_id().expect("the agent");
	let host = app.session.current_host();
	app.session.review_git(Place::new(host, root), None);
	app.render();
	run(&mut session, "git wait");

	// The question on two lines, in the comment's composer.
	for line in ["git pick 2", "wait 100", "key c", "wait 100"] {
		run(&mut session, line);
	}
	run(&mut session, &format!("type \"{QUESTION}\""));
	if local {
		click(&mut session, ".kd-ask", &[]);
		run(&mut session, &format!("expect \"{QUESTION}\""));
		assert!(heard(&mut session, agent).contains(QUESTION));
		return;
	}
	for (before, under, after) in
		[(&[][..], &[LOST, BACK][..], &[][..]), (&[LOST], &[BACK], &[]), (&[LOST], &[], &[BACK])]
	{
		for line in before {
			run(&mut session, line);
		}
		click(&mut session, ".kd-ask", under);
		for line in after {
			run(&mut session, line);
		}
		run(&mut session, "wait 300");
		assert_eq!(shown(&mut session, ".kd-cbox"), 1, "the question stays");
		assert!(!heard(&mut session, agent).contains(QUESTION), "{before:?} {under:?}");
	}

	// Saved, it goes with the review's comments.
	run(&mut session, "key Meta+Enter");
	run(&mut session, "git wait");
	run(&mut session, LOST);
	click(&mut session, ".gr-ask", &[]);
	run(&mut session, BACK);
	run(&mut session, "wait 300");
	assert!(!heard(&mut session, agent).contains("review comments"));
	click(&mut session, ".gr-ask", &[]);
	run(&mut session, &format!("expect \"{QUESTION}\""));
	assert!(heard(&mut session, agent).contains(QUESTION), "the link is up");
}
