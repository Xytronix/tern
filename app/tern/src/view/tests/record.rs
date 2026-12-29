//! What the controls of a pane recording say: stopping one names the upload
//! only where the window uploads.

use std::time::Duration;

use crate::{
	account::{SECRET_ACCOUNT, Stored},
	daemon::{
		client::{self, Client, Welcome},
		identity::Identity,
		wire::{self, RecordPhase, RecordState, Reply},
	},
	session::{Session, hosts::native, tests::Played},
	settings::{CONFIG_DIR_ENV, Settings},
	view::{Tern, account, commands::Command, menus, record},
};

/// A window on a daemon that records panes, its one pane running a
/// program; no account can sign in there, as on a phone.
fn window() -> (Tern, Client, u64) {
	let settings = Settings::default();
	let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
	let (client, _) = client::recording(wire::VERSION, None);
	app.session.attach(client.clone(), Welcome {
		ids:      1,
		layout:   None,
		identity: Identity::local(),
		conn:     1,
		build:    None,
		version:  wire::VERSION,
		plugins:  None,
		window:   Some(String::new()),
	});
	app.session.set_wake(stencil_thread::Wake::Noop);
	app.ui.set_viewport(1280.0, 800.0, 1.0);
	let id = app.session.focus_id().expect("a pane");
	app.session.pane_mut(id).expect("the pane").term = Some(stencil_term::Terminal::remote(
		stencil_term::Screen::with_config(80, 24, stencil_term::Config::default()),
		Played,
		&stencil_term::Inbox::new(),
	));
	app.render();
	(app, client, id)
}

/// What the pane menu, the palette and the control's tooltip and
/// accessible name each call stopping pane `id`'s recording.
fn stop_names(app: &mut Tern, id: u64) -> [String; 4] {
	let press = stencil_termview::GridMenu { x: 100.0, y: 100.0, ..Default::default() };
	menus::pane_menu(app, id, press);
	app.ui.update(2000.0);
	let rows = app
		.ui
		.query_all(".pop:not(.closing) .mi")
		.expect("a selector");
	let menu = rows
		.into_iter()
		.map(|row| app.ui.text_content(row))
		.find(|name| name.starts_with("Stop recording"))
		.expect("the menu stops the recording");
	menus::close(app);
	assert!(Command::RecordPane.available(app));
	let palette = Command::RecordPane.label_in(app).into_owned();
	let [stop] = app.ui.query_all(".tn-rec-stop").expect("a selector")[..] else {
		panic!("one Stop button");
	};
	let [title, name] = ["title", "aria-label"].map(|attr| {
		let value = app.ui.attr(stop, attr).and_then(|v| v.text());
		value.expect("a name").into_owned()
	});
	[menu, palette, title, name]
}

/// The daemon says that pane `id` is recorded.
fn hear_recording(app: &mut Tern, client: &Client, id: u64) {
	let state = RecordState { phase: RecordPhase::Recording, elapsed_ms: 0 };
	client.hear(Reply::Recording { pane: native(id), state: Some(state) });
	record::poll(app);
	app.render();
}

#[test]
fn every_stop_control_names_the_upload_only_where_the_window_uploads() {
	let (mut app, client, id) = window();
	hear_recording(&mut app, &client, id);
	assert_eq!(stop_names(&mut app, id), ["Stop recording"; 4], "no account here");

	let signed_in = account::Script::SignedIn { name: None, picture: None };
	assert!(signed_in.run(&mut app).is_ok());
	assert_eq!(stop_names(&mut app, id), ["Stop recording and upload"; 4], "signed in");

	assert!(account::Script::SignedOut.run(&mut app).is_ok());
	assert_eq!(stop_names(&mut app, id), ["Stop recording"; 4], "signed out");
}

/// Stop asks the account worker for a token even where the saved session
/// could not be read at launch (a keyring left locked), so a clip can go up.
#[test]
fn a_session_not_read_yet_still_names_the_upload() {
	let dir = tempfile::tempdir().expect("a config directory");
	// SAFETY: nextest runs each test in a process of its own; nothing
	// else reads the environment here.
	unsafe { std::env::set_var(CONFIG_DIR_ENV, dir.path()) };
	stencil_secrets::boot(stencil_window::Mode::Headless);
	let secrets = stencil_secrets::secrets();
	secrets
		.set(SECRET_ACCOUNT, b"{")
		.expect("an unreadable session");
	let (mut app, client, id) = window();
	hear_recording(&mut app, &client, id);
	let (tx, woken) = flume::unbounded();
	let wake = stencil_thread::Wake::new(move || {
		let _ = tx.send(());
	});
	let heard = |app: &mut Tern| {
		woken
			.recv_timeout(Duration::from_secs(10))
			.expect("the account worker answers");
		account::poll(app);
	};
	account::launch(&mut app);
	account::attach(&mut app, wake);
	heard(&mut app);
	assert!(account::signed_out(&app));
	assert_eq!(stop_names(&mut app, id), ["Stop recording and upload"; 4], "not read");

	// The store opens and holds no session: nothing can go up.
	Stored::delete(&secrets).expect("delete");
	let access = account::access(&app).expect("a worker");
	assert!(access.token(Duration::from_secs(10)).is_err());
	heard(&mut app);
	assert_eq!(stop_names(&mut app, id), ["Stop recording"; 4], "no session");
}

#[test]
fn record_pane_speaks_of_uploads_only_where_someone_can_sign_in() {
	for can_sign_in in [false, true] {
		let (mut app, _client, id) = window();
		if can_sign_in {
			assert!(account::Script::SignedOut.run(&mut app).is_ok());
		}
		record::toggle(&mut app, id);
		let toasts = app.ui.query_all(".toast").expect("a selector");
		let told = toasts
			.into_iter()
			.any(|t| app.ui.text_content(t).contains("upload"));
		assert_eq!(told, can_sign_in);
		assert!(account::is_shown(&app), "the sign-in card answers");
	}
}
