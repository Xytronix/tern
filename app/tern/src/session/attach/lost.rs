//! What a lost host's panes keep of their terminals.

use super::*;

/// The panes of a lost host keep their last screen to be read, another
/// host's run on, and the screen its host sends again replaces the kept one.
#[test]
fn a_lost_hosts_panes_keep_their_text_until_their_screens_come_again() {
	use stencil_term::{Inbox, Screen, Terminal};

	use crate::{
		daemon::{
			client,
			identity::Identity,
			wire::{Reply, Request, VERSION},
		},
		session::tests::Played,
	};

	let mut s = Session::new(crate::settings::Settings::default(), PathBuf::from("/tmp"), true);
	s.set_wake(stencil_thread::Wake::Noop);
	let welcome = |layout| Welcome {
		ids: 1,
		layout,
		identity: Identity::local(),
		conn: 1,
		build: None,
		version: VERSION,
		plugins: None,
		window: Some(String::new()),
	};
	let screen = |text: &str| {
		let mut screen = Screen::new(20, 4);
		screen.feed(text.as_bytes());
		screen
	};
	let mut attach = |address: &str| {
		let (client, _) = client::recording(VERSION, None);
		let host = s
			.attach_client(address, client, welcome(None))
			.expect("attaches");
		let pane = s
			.panes
			.iter_mut()
			.find(|p| host_of(p.id) == host)
			.expect("its pane");
		pane.term = Some(Terminal::remote(screen("before"), Played, &Inbox::new()));
		(host, pane.id)
	};
	let ((one, lost), (_, other)) = (attach("me@one"), attach("me@two"));
	let layout = serde_json::to_string(&s.structure(one)).expect("structure serializes");

	s.lose_host(one);
	let pane = s.pane(lost).expect("it stays");
	assert!(pane.term.is_none() && !pane.alive() && pane.error.is_some(), "not a live one");
	let kept = pane.kept().expect("its text stays");
	assert_eq!(kept.screen().scrollback_text(), "before\n");
	let pane = s.pane(other).expect("the other host's");
	assert!(pane.term.is_some() && pane.kept().is_none() && pane.alive());

	let (client, _) = client::recording(VERSION, None);
	s.attach_host(one, client.clone(), welcome(Some(layout)));
	assert!(s.pane(lost).is_some_and(|p| p.kept().is_some()), "until the new screen came");
	client.replay(Reply::Snapshot {
		pane:       native(lost),
		cols:       20,
		rows:       4,
		exited:     None,
		keep_open:  false,
		screen:     Bytes::from(screen("before\r\nafter").save()),
		instance:   1,
		restart_id: 0,
	});
	s.apply_daemon();
	let pane = s.pane(lost).expect("it stays");
	assert!(pane.ended.is_none() && pane.alive(), "the kept one is freed");
	let live = pane.term.as_ref().expect("its live screen");
	assert_eq!(live.screen().scrollback_text(), "before\nafter\n", "nothing twice");

	// Lost again, and its program is gone when the host is back, each time.
	for _ in 0..2 {
		s.lose_host(one);
		s.restart(lost);
		assert!(s.pane(lost).is_some_and(|p| p.kept().is_some()), "nothing can start there");
		let layout = serde_json::to_string(&s.structure(one)).expect("structure serializes");
		let (client, sent) = client::recording(VERSION, None);
		s.attach_host(one, client.clone(), welcome(Some(layout)));
		s.apply_daemon();
		assert!(!s.gone(lost), "the host has not said yet");
		s.retry(lost);
		client.replay(Reply::Panes { epoch: 8, panes: Vec::new() });
		s.apply_daemon();
		s.retry(lost);
		assert!(s.gone(lost));
		let pane = s.pane(lost).expect("it stays");
		assert_eq!(pane.error.as_deref(), Some("The session is gone"));
		let kept = pane.kept().expect("its text stays");
		assert_eq!(kept.screen().scrollback_text(), "before\nafter\n");
		assert!(
			!sent
				.lock()
				.iter()
				.any(|r| matches!(r, Request::Spawn(_) | Request::RestartPane { .. })),
			"nothing starts by itself"
		);
	}
	s.close_pane(lost);
	assert!(s.pane(lost).is_none(), "closing it frees its text");
}

/// A page over a chat as its host was lost is not kept over it, still when
/// the host is back without the session; one that runs it shows the page
/// again.
#[test]
fn a_page_over_a_lost_chat_comes_back_only_with_its_program() {
	use serde_json::{Value, json};
	use stencil_term::{Config, Inbox, Screen, SurfaceEnv, Terminal};

	use crate::{
		daemon::{
			client,
			identity::Identity,
			wire::{Reply, VERSION},
		},
		session::tests::Played,
	};

	let config = Config { surfaces: true, ..Config::default() };
	let mut screen = Screen::with_config(40, 10, config);
	screen.set_surface_env(SurfaceEnv { enabled: true, ..SurfaceEnv::default() });
	for (id, mode, text) in [("chat", "inline", "hello"), ("prefs", "screen", "Appearance")] {
		let mut say = |verb: &str, body: Value| {
			screen.feed(format!("\x1b_tsp;{verb};{body}\x1b\\").as_bytes());
		};
		say("o", json!({"id": id, "mode": mode}));
		say(
			"f",
			json!({"sf": id, "s": 1, "ops": [["add", "main", id, null, {"id": "main", "k": "col", "c": [
				{"id": "t", "k": "text", "p": {"text": text}},
			]}]]}),
		);
	}
	let page = |term: &Terminal| {
		let page = term.screen().surfaces().page();
		page.map(|s| s.id().to_owned())
	};
	let snapshot = Bytes::from(screen.save());

	let mut s = Session::new(crate::settings::Settings::default(), PathBuf::from("/tmp"), true);
	s.set_wake(stencil_thread::Wake::Noop);
	let welcome = |layout| Welcome {
		ids: 1,
		layout,
		identity: Identity::local(),
		conn: 1,
		build: None,
		version: VERSION,
		plugins: None,
		window: Some(String::new()),
	};
	let (client, _) = client::recording(VERSION, None);
	let host = s
		.attach_client("me@one", client, welcome(None))
		.expect("attaches");
	let id = s.focus_id().expect("its pane");
	let term = Terminal::remote(screen, Played, &Inbox::new());
	assert_eq!(page(&term).as_deref(), Some("prefs"), "the page covers the chat");
	s.pane_mut(id).expect("the pane").term = Some(term);

	for runs in [true, false] {
		s.lose_host(host);
		let kept = |s: &Session| {
			let kept = s.pane(id).and_then(Pane::kept).expect("its text stays");
			assert_eq!(page(kept), None, "nothing covers the chat");
			let mut said = kept.screen().surfaces().iter().map(|s| s.doc().text());
			assert!(said.any(|text| text.contains("hello")), "the chat is there");
		};
		kept(&s);
		let layout = serde_json::to_string(&s.structure(host)).expect("structure serializes");
		let (client, _) = client::recording(VERSION, None);
		s.attach_host(host, client.clone(), welcome(Some(layout)));
		if !runs {
			client.replay(Reply::Panes { epoch: 8, panes: Vec::new() });
			s.apply_daemon();
			assert!(s.gone(id));
			kept(&s);
			continue;
		}
		client.replay(Reply::Snapshot {
			pane:       native(id),
			cols:       40,
			rows:       10,
			exited:     None,
			keep_open:  false,
			screen:     snapshot.clone(),
			instance:   1,
			restart_id: 0,
		});
		s.apply_daemon();
		let live = s.pane(id).and_then(|p| p.term.as_ref()).expect("live");
		assert_eq!(page(live).as_deref(), Some("prefs"));
	}
}

/// A click in the kept UI of a plugin's block goes nowhere, neither to the
/// plugin nor through a capability the user approved, also once its host is
/// attached again and the plugin still runs there; the block's live screen
/// brings a UI that reaches both.
#[test]
fn a_kept_plugin_ui_reaches_its_plugin_only_once_live_again() {
	use stencil_term::Screen;
	use tern_plugins::{
		catalog::{BlockType, Catalog, Entry, MAIN_UI, Status, UiBundle},
		replica::Frame,
	};

	use crate::{
		daemon::{
			client,
			identity::Identity,
			wire::{Reply, Request, VERSION},
		},
		session::file::Where,
		view::Tern,
	};

	let bundle = UiBundle {
		name: MAIN_UI.into(),
		source: r#"return {
			mount=function(ui) ui.el("go","","button"); ui.text("go","Go"); ui.bind("go","click") end,
			event=function(ui)
				ui.send("go","click","")
				pcall(ui.cap.call,"git","stage",{paths={"a"}})
			end,
		}"#
		.into(),
		capabilities: vec!["git".into(), "git.write".into()],
		..UiBundle::default()
	}
	.sealed();
	let hash = bundle.hash.clone();
	let catalog = Catalog {
		plugins: vec![Entry {
			id: "hello".into(),
			status: Status::Ready,
			host: true,
			blocks: vec![BlockType {
				id: "counter".into(),
				title: "Counter".into(),
				..BlockType::default()
			}],
			ui: vec![bundle],
			..Entry::default()
		}],
		..Catalog::default()
	}
	.to_json();
	let welcome = |layout| Welcome {
		ids: 1,
		layout,
		identity: Identity::local(),
		conn: 1,
		build: None,
		version: VERSION,
		plugins: Some(catalog.clone()),
		window: Some(String::new()),
	};
	let mut s = Session::new(crate::settings::Settings::default(), PathBuf::from("/tmp"), true);
	s.set_wake(stencil_thread::Wake::Noop);
	let (client, sent) = client::recording(VERSION, None);
	let host = s
		.attach_client("me@one", client.clone(), welcome(None))
		.expect("attaches");
	let id = s
		.new_plugin_block(host, "hello.counter", Vec::new(), None, Where::Below)
		.expect("its block");
	let frame = Frame {
		headless: false,
		plugin:   "hello".into(),
		bundle:   hash,
		epoch:    7,
		base:     0,
		revision: 1,
		data:     serde_json::json!({}),
		ops:      Vec::new(),
	};
	client.replay(Reply::UiFrame {
		pane:   native(id),
		packet: frame.encode().expect("encodes").into(),
	});
	let approved = || Reply::HostSettings {
		settings: serde_json::json!({"plugin_grants": {"hello/main": ["git", "git.write"]}})
			.to_string(),
		error:    String::new(),
	};
	client.replay(approved());
	s.apply_daemon();

	let mut app = Tern::new(s);
	app.ui.set_viewport(1280.0, 800.0, 1.0);
	let click = |app: &mut Tern| {
		app.render();
		let go = app
			.ui
			.query_all(".plugin-mount button")
			.expect("a selector");
		assert_eq!(go.len(), 1, "its UI shows");
		app.ui.click(go[0]);
		app.drain_deferred();
		crate::caps::window::poll(app);
	};
	let heard = |sent: &parking_lot::Mutex<Vec<Request>>| {
		let sent = sent.lock();
		let count = |of: fn(&Request) -> bool| sent.iter().filter(|r| of(r)).count();
		(
			count(|r| matches!(r, Request::PluginUiInput { .. })),
			count(|r| matches!(r, Request::CapCall { .. })),
		)
	};
	click(&mut app);
	assert_eq!(heard(&sent), (1, 1), "a live one's click reaches the plugin and its files");

	app.session.lose_host(host);
	click(&mut app);
	let layout = serde_json::to_string(&app.session.structure(host)).expect("structure serializes");
	let (client, sent) = client::recording(VERSION, None);
	app.session
		.attach_host(host, client.clone(), welcome(Some(layout)));
	client.replay(approved());
	app.session.apply_daemon();
	assert!(app.session.pane(id).is_some_and(|p| p.kept().is_some()), "its screen is still to come");
	click(&mut app);
	assert_eq!(heard(&sent), (0, 0), "the kept one's goes nowhere");

	client.replay(Reply::Snapshot {
		pane:       native(id),
		cols:       20,
		rows:       4,
		exited:     None,
		keep_open:  false,
		screen:     Bytes::from(Screen::new(20, 4).save()),
		instance:   1,
		restart_id: 0,
	});
	app.session.apply_daemon();
	assert!(app.session.pane(id).is_some_and(|p| p.kept().is_none()), "live again");
	app.render();
	assert_eq!(heard(&sent), (0, 0), "nor does it later");
	click(&mut app);
	assert_eq!(heard(&sent), (1, 1));
}
