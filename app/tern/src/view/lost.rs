//! Links to files that are not there.
//!
//! A clicked link's file is looked at first ([`follow`]): on this machine's
//! disk, else through its host's file hub. One that is there opens; one that
//! could not be looked at opens too, as a file that must exist, so its block
//! says what is wrong. So does one that is gone while its hub, or a block here,
//! still has text of it. Any other that is not there never opens as a new,
//! empty file: the hub looks for it ([`Files::locate`]) and the palette lists
//! what it found ([`Scope::Missing`]), nothing opening by itself. A deleted
//! file's last version shows in a git block, which is read-only.
//!
//! [`Files::locate`]: crate::files::client::Files::locate
//! [`Scope::Missing`]: super::palette::Scope::Missing

use std::{path::PathBuf, rc::Rc};

use stencil_git::{
	model::{DiffRequest, Scope, Whitespace},
	repos::Place,
};
use stencil_i18n::tr;

use super::{
	Tern,
	file::{self, FileRef, Open, Where},
	palette,
};
use crate::files::wire::{EntryKind, Error, Located};

/// The missing file last looked for, and what was found.
#[derive(Default)]
pub struct Lost {
	/// The look under way ([`crate::files::client::Files::locate`]).
	ticket:           Option<u64>,
	/// The link followed.
	pub(super) link:  Option<Link>,
	/// What was found.
	pub(super) found: Located,
	/// Why nothing could be looked for.
	pub(super) error: Option<String>,
	/// The last version git block `.0` shows once its repository is open.
	opening:          Option<(u64, DiffRequest)>,
	/// The click whose file its host is asked about ([`follow`]).
	click:            Option<Rc<Click>>,
	/// The git block and path a last version opens in, and the line and column
	/// (0-based) its link named.
	landing:          Option<(u64, String, u32, u32)>,
}

/// A file link followed from a pane.
#[derive(Clone)]
pub struct Link {
	/// The file it leads to.
	pub file:    FileRef,
	/// Its path as written.
	pub written: String,
	/// Line (1-based).
	pub line:    Option<u32>,
	/// Column (1-based).
	pub col:     Option<u32>,
}

/// A clicked link waiting for its host.
struct Click {
	/// The pane it is in.
	pane:  u64,
	/// The block that had the focus.
	focus: Option<u64>,
}

/// Which links ask the plugins' `tern.route.open` handlers first, by what
/// they lead to.
#[derive(Clone, Copy)]
pub struct Routes {
	/// A file.
	pub file:    bool,
	/// A folder.
	pub folder:  bool,
	/// Nothing.
	pub missing: bool,
}

impl Lost {
	/// Whether the look for the file is still under way.
	pub(super) const fn searching(&self) -> bool {
		self.ticket.is_some()
	}
}

/// Follows `link`, clicked in pane `pane`: opens its file placed as `how`
/// (`routes`: when the plugins' `tern.route.open` handlers decide first), shows
/// a folder in the Files pane, or looks for a file that is not there.
///
/// The hub is asked about another machine's file, and whether it holds text for
/// one missing here. Its answer may take a while: it is dropped once the user
/// went on ([`cancel`], or another block took the focus).
pub(super) fn follow(app: &mut Tern, pane: u64, mut link: Link, how: Where, routes: Routes) {
	cancel(app);
	#[cfg(native)]
	let here = crate::session::hosts::on_this_machine(link.file.host);
	// The Files pane shows a folder under the name the link gives it.
	#[cfg(native)]
	if here && link.file.path.is_dir() {
		go(app, pane, link, how, routes, Ok(EntryKind::Dir), false);
		return;
	}
	// The path looked at is the one that opens: a `file://` URL's may still
	// hold a `..`.
	link.file.path =
		file::resolve_at(link.file.host, &link.file.path, || file::pane_dir(app, pane).to_path_buf());
	#[cfg(native)]
	if here {
		let kind = match std::fs::metadata(&link.file.path) {
			Ok(meta) if meta.is_dir() => Ok(EntryKind::Dir),
			Ok(_) => Ok(EntryKind::File),
			Err(error) => Err(Error::of_stat(error)),
		};
		if kind != Err(Error::NotFound) {
			go(app, pane, link, how, routes, kind, false);
			return;
		}
	}
	let file = link.file.clone();
	let click = Rc::new(Click { pane, focus: app.session.focus_id() });
	app.lost.click = Some(Rc::clone(&click));
	file::stat_path(app, &file, move |app, looked| {
		if app
			.lost
			.click
			.take_if(|waiting| Rc::ptr_eq(waiting, &click))
			.is_none()
		{
			return;
		}
		let focus = app.session.focus_id();
		if app.session.pane(pane).is_some() && (focus == click.focus || focus == Some(click.pane)) {
			// A block here is known by its file's canonical path.
			if looked.held && crate::session::hosts::on_this_machine(link.file.host) {
				link.file.path = PathBuf::from(&looked.path);
			}
			let kind = match looked.stat {
				Ok(stat) => {
					// The Files pane reads no `~`, which only the host can expand.
					if stat.kind == EntryKind::Dir && link.file.path.starts_with("~") {
						link.file.path = PathBuf::from(looked.path);
					}
					Ok(stat.kind)
				},
				// Only files missing here are asked about: without the hub's word
				// they still are.
				Err(_) if crate::session::hosts::on_this_machine(link.file.host) => {
					Err(Error::NotFound)
				},
				Err(error) => Err(error),
			};
			go(app, pane, link, how, routes, kind, looked.held);
		}
	});
}

/// The user went on to something else: a link clicked before opens nothing
/// over it.
pub(super) fn cancel(app: &mut Tern) {
	app.lost.click = None;
}

/// Whether a followed link's file is still being looked at.
pub(super) const fn waiting(app: &Tern) -> bool {
	app.lost.click.is_some()
}

/// Follows `link` now that its file was looked at (`held`: it is missing, but
/// its hub holds text for it).
fn go(
	app: &mut Tern,
	pane: u64,
	link: Link,
	how: Where,
	routes: Routes,
	kind: Result<EntryKind, Error>,
	held: bool,
) {
	app.session.focus(pane);
	// A plugin may handle the open without rendering the focus change.
	app.edited();
	let open = Open { file: link.file.clone(), line: link.line, col: link.col, how };
	match kind {
		Err(Error::NotFound) if !held && !file::holds_text(app, &link.file) => {
			if !(routes.missing && file::link_routed(app, open)) {
				look(app, pane, link);
			}
		},
		Ok(EntryKind::Dir) => {
			if !(routes.folder && file::link_routed(app, open)) {
				super::files::open_dir(app, &link.file);
			}
		},
		_ => file::open_link(app, open, routes.file, kind.is_err()),
	}
}

/// Looks for the missing file of `link`, listing what turns up in the
/// palette; a host too old to look only hears that the file is not there.
fn look(app: &mut Tern, pane: u64, link: Link) {
	let dir = file::pane_dir(app, pane).to_path_buf();
	stop(app);
	let FileRef { host, path } = &link.file;
	let Some(ticket) = file::locate(app, *host, &dir, path, link.written.clone()) else {
		app.session.out.toast(crate::session::Toast {
			level: stencil_kit::ToastLevel::Error,
			text:  tr!("core.view.file_not_found").into_owned(),
			sub:   link.file.path.display().to_string(),
			pane:  Some(pane),
		});
		app.render();
		return;
	};
	palette::open(app);
	app.lost = Lost { ticket: Some(ticket), link: Some(link), ..Lost::default() };
	palette::set_scope(app, palette::Scope::Missing);
}

/// Ends the look under way (the palette closed, another link was followed).
pub(super) fn stop(app: &mut Tern) {
	if let Some(ticket) = app.lost.ticket.take() {
		file::end_locate(app, ticket);
	}
}

/// Takes what look `ticket` found, or why it failed; false for another's.
pub(super) fn answer(app: &mut Tern, ticket: u64, found: Result<Located, &Error>) -> bool {
	if app.lost.ticket != Some(ticket) {
		return false;
	}
	app.lost.ticket = None;
	match found {
		Ok(found) => app.lost.found = found,
		Err(error) => app.lost.error = Some(error.to_string()),
	}
	palette::missing_changed(app);
	true
}

/// Shows the deleted file's last version in a git block over the tab, whole
/// and read-only.
pub(super) fn open_last_version(app: &mut Tern) {
	let (Some(last), Some(link)) = (app.lost.found.deleted.clone(), &app.lost.link) else {
		return;
	};
	let at = link
		.line
		.map(|line| (line.max(1) - 1, link.col.unwrap_or(1).max(1) - 1));
	let place = Place::new(link.file.host, PathBuf::from(last.root));
	let place = match super::git::block_root(app, &place) {
		Ok(place) => place,
		Err(why) => {
			app.session.out.toast(crate::session::Toast {
				level: stencil_kit::ToastLevel::Error,
				text:  super::git::cannot_open().into_owned(),
				sub:   why,
				pane:  None,
			});
			app.render();
			return;
		},
	};
	let git = app.session.new_git(place, Where::Glimpse);
	app.session.focus(git);
	app.lost.landing = at.map(|(line, col)| (git, last.path.clone(), line, col));
	app.lost.opening = Some((git, DiffRequest {
		path:       last.path,
		old_path:   None,
		scope:      Scope::Commit(last.rev),
		whitespace: Whitespace::default(),
	}));
	app.render();
	poll(app);
}

/// The line and column the last version `path`, just shown in git block `id`,
/// opens at; told once.
pub(super) fn landing(app: &mut Tern, id: u64, path: &str) -> Option<(u32, u32)> {
	let (.., line, col) = app
		.lost
		.landing
		.take_if(|(block, last, ..)| *block == id && last == path)?;
	Some((line, col))
}

/// Shows the last version waiting for its repository, once that is open; none
/// once its block is gone.
pub fn poll(app: &mut Tern) {
	let Some((id, _)) = app.lost.opening else {
		return;
	};
	let Some(root) = super::git::root(app, id) else {
		app.lost.opening = None;
		return;
	};
	if app.session.repos.get(&root).is_none()
		|| super::git::view(app, id).is_none_or(|view| view.root != root)
	{
		return;
	}
	if let Some((id, request)) = app.lost.opening.take() {
		super::git::review::show_meanwhile(app, id, request);
		app.render_heard();
	}
}

#[cfg(all(test, unix))]
pub(super) mod tests {
	use std::{
		path::Path,
		sync::Arc,
		time::{Duration, Instant},
	};

	use stencil_editor::Load;
	use stencil_platform::Event;
	use stencil_textbuf::ChangeSet;

	use super::*;
	use crate::{
		daemon::{client::Client, wire},
		files::{
			client::{FileEvent, Files},
			hub::Hub,
		},
		session::{
			Session,
			hosts::{HostId, LOCAL},
		},
		settings::Settings,
	};

	const NO_ROUTES: Routes = Routes { file: false, folder: false, missing: false };

	/// Tern in a repository holding `src/a.rs`, `old/b.rs` and `new/b.rs`.
	pub(in crate::view) fn tern() -> (tempfile::TempDir, Tern) {
		let dir = tempfile::tempdir().expect("a folder");
		for file in ["src/a.rs", "old/b.rs", "new/b.rs"] {
			let path = dir.path().join(file);
			std::fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
			std::fs::write(path, "one\ntwo\nthree\n").expect("a file");
		}
		let init = std::process::Command::new("git")
			.args(["init", "-q"])
			.current_dir(dir.path())
			.status();
		assert!(init.expect("git runs").success());
		let mut app = Tern::new(Session::new(Settings::default(), dir.path().to_path_buf(), true));
		app.ui.set_viewport(1280.0, 800.0, 1.0);
		app.files
			.serve_local(&Arc::new(Hub::start(None).expect("a hub")));
		(dir, app)
	}

	/// Attaches a host served from this machine, speaking protocol `level`.
	fn attach(app: &mut Tern, dir: &Path, level: u32) -> HostId {
		let socket = crate::daemon::private_socket(dir);
		let path = socket.clone();
		stencil_thread::Builder::new("tern-test-daemon", stencil_thread::Qos::User)
			.spawn(move || crate::daemon::serve(&path))
			.expect("a daemon thread");
		let deadline = Instant::now() + Duration::from_secs(5);
		let (client, welcome) = loop {
			match Client::connect_to(&socket) {
				Ok(attached) => break attached,
				Err(error) => {
					assert!(Instant::now() < deadline, "no daemon: {error}");
					std::thread::sleep(Duration::from_millis(5));
				},
			}
		};
		client.pretend_level(level);
		let host = app
			.session
			.attach_client("box", client, welcome)
			.expect("the host attaches");
		// Rendering connects the file client to it.
		app.render();
		host
	}

	/// Clicks a link to `path` on `host` as [`crate::view::follow_link`] does.
	fn click(app: &mut Tern, host: HostId, path: &Path) {
		let pane = app.session.focused().expect("a pane").id;
		let written = path
			.file_name()
			.expect("a name")
			.to_string_lossy()
			.into_owned();
		let file = FileRef { host, path: path.to_path_buf() };
		let link = Link { file, written, line: Some(2), col: None };
		follow(app, pane, link, Where::Default, NO_ROUTES);
	}

	fn until(app: &mut Tern, what: &str, done: impl Fn(&Tern) -> bool) {
		let deadline = Instant::now() + Duration::from_secs(10);
		while !done(app) {
			assert!(Instant::now() < deadline, "waited for {what}");
			file::poll(app);
			app.render();
			std::thread::sleep(Duration::from_millis(2));
		}
	}

	/// Follows a link to `path` on this machine that could not be looked at.
	fn click_unchecked(app: &mut Tern, path: &Path) {
		let pane = app.session.focused().expect("a pane").id;
		let file = FileRef { host: LOCAL, path: path.to_path_buf() };
		let link = Link { file, written: String::new(), line: None, col: None };
		let down = Err(Error::Io(String::from("the link is down")));
		go(app, pane, link, Where::Default, NO_ROUTES, down, false);
	}

	/// Types into `path` on `host` in another window, `files`, unsaved.
	fn type_elsewhere(files: &mut Files, host: HostId, path: &Path) {
		let doc = files.open(&FileRef { host, path: path.to_path_buf() }, false);
		let deadline = Instant::now() + Duration::from_secs(10);
		let hear = |files: &mut Files, what: &str, done: fn(&FileEvent) -> bool| {
			while !files.poll().collect::<Vec<_>>().iter().any(done) {
				assert!(Instant::now() < deadline, "waited for {what}");
				std::thread::sleep(Duration::from_millis(2));
			}
		};
		hear(files, "the text", |e| matches!(e, FileEvent::Loaded { .. }));
		files.edit(doc, &ChangeSet::insert(14, 0, "unsaved "));
		hear(files, "the edit", |e| matches!(e, FileEvent::Edited { ack: true, .. }));
	}

	/// Clicks a link to deleted `path` on `host`, whose unsaved text shows.
	fn shows_unsaved(app: &mut Tern, host: HostId, path: &Path) {
		click(app, host, path);
		until(app, "the hub's answer", |app| !waiting(app));
		assert!(!palette::is_open(app), "the text is not lost");
		let file = FileRef { host, path: path.to_path_buf() };
		until(app, "its text", |app| file::open_text(app, &file).is_some());
		let (text, _) = file::open_text(app, &file).expect("loaded");
		assert_eq!(text.to_string(), "unsaved one\ntwo\nthree\n");
		let focus = app.session.focus_id().expect("a block");
		assert_eq!(app.session.blocks_showing(&file), [focus]);
	}

	/// Opens `path` on this machine on purpose; its block.
	fn open(app: &mut Tern, path: &Path) -> u64 {
		let file = FileRef { host: LOCAL, path: path.to_path_buf() };
		file::open(app, Open::new(file, Where::Default)).expect("a block")
	}

	fn loaded(app: &Tern, block: u64) -> bool {
		app.files.load_of(block) == Some(&Load::Ready)
	}

	fn listed(app: &Tern) -> Vec<&str> {
		app.lost
			.found
			.near
			.iter()
			.map(|near| near.path.rsplit_once('/').expect("a folder").0)
			.map(|dir| dir.rsplit_once('/').expect("a parent").1)
			.collect()
	}

	fn opened(app: &Tern, host: HostId, path: &Path) -> bool {
		let file = FileRef { host, path: path.to_path_buf() };
		!app.session.blocks_showing(&file).is_empty()
	}

	/// Clicks links to a missing file and to an existing one on `host`.
	fn follows_links(app: &mut Tern, host: HostId, root: &Path) {
		let gone = root.join("b.rs");
		click(app, host, &gone);
		until(app, "the look", |app| app.lost.link.is_some() && !app.lost.searching());
		assert_eq!(app.lost.error, None);
		let mut dirs = listed(app);
		dirs.sort_unstable();
		assert_eq!(dirs, ["new", "old"]);
		assert!(palette::is_open(app), "the matches are listed");
		assert!(!opened(app, host, &gone), "no new file in its place");
		assert!(!opened(app, host, &root.join("new/b.rs")), "nothing opens by itself");
		palette::close(app);
		let here = root.join("src/a.rs");
		click(app, host, &here);
		until(app, "the file", |app| opened(app, host, &here));
	}

	#[test]
	fn a_look_at_a_host_that_cannot_be_asked_asks_to_be_heard() {
		use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

		let (dir, mut app) = tern();
		let woken = Arc::new(AtomicBool::new(false));
		let wake = Arc::clone(&woken);
		app.files
			.set_wake(stencil_thread::Wake::new(move || wake.store(true, Relaxed)));
		woken.store(false, Relaxed);
		let file = FileRef { host: 7, path: dir.path().join("src/a.rs") };
		let told = Arc::new(AtomicBool::new(false));
		let tell = Arc::clone(&told);
		file::stat(&mut app, &file, move |_, stat| tell.store(stat.is_err(), Relaxed));
		assert!(woken.load(Relaxed), "nothing else polls for the failure");
		file::poll(&mut app);
		assert!(told.load(Relaxed));
	}

	#[test]
	fn a_link_to_an_open_file_leaves_later_opens_alone() {
		let (dir, mut app) = tern();
		let path = dunce::canonicalize(dir.path())
			.expect("a folder")
			.join("src/a.rs");
		let shown = open(&mut app, &path);
		until(&mut app, "the file", |app| loaded(app, shown));
		click_unchecked(&mut app, &path);
		assert!(file::close_pane(&mut app, shown));
		app.render();
		std::fs::remove_file(&path).expect("the file");
		let new = open(&mut app, &path);
		until(&mut app, "a new file", |app| loaded(app, new));
	}

	#[test]
	fn a_missing_file_a_link_could_not_check_is_new_only_on_purpose() {
		let (dir, mut app) = tern();
		let path = dunce::canonicalize(dir.path())
			.expect("a folder")
			.join("none.rs");
		click_unchecked(&mut app, &path);
		let file = FileRef { host: LOCAL, path: path.clone() };
		let [shown] = app.session.blocks_showing(&file)[..] else {
			panic!("one block");
		};
		until(&mut app, "the error", |app| matches!(app.files.load_of(shown), Some(Load::Failed(_))));
		assert_eq!(open(&mut app, &path), shown);
		until(&mut app, "a new file", |app| loaded(app, shown));
	}

	#[test]
	fn a_link_to_a_deleted_file_goes_to_the_block_with_its_unsaved_text() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let first = app.session.focused().expect("a pane").id;
		let far = attach(&mut app, &root, wire::VERSION);
		// Another way to the same folder.
		std::os::unix::fs::symlink("src", root.join("alias")).expect("a symlink");
		for (host, name, linked) in [(LOCAL, "src/a.rs", "alias/a.rs"), (far, "old/b.rs", "old/b.rs")]
		{
			let path = root.join(name);
			app.session.focus(first);
			let file = FileRef { host, path: path.clone() };
			let block =
				file::open(&mut app, Open::new(file.clone(), Where::Default)).expect("a block");
			until(&mut app, "the file", |app| loaded(app, block));
			let text = file::open_document(&mut app, block, &file, false);
			file::replace_document(&mut app, text, "unsaved one\ntwo\nthree\n");
			std::fs::remove_file(&path).expect("the file");
			app.session.focus(first);
			click(&mut app, host, &root.join(linked));
			until(&mut app, "the hub's answer", |app| !waiting(app));
			assert!(!palette::is_open(&app), "{name}: the text is not lost");
			assert_eq!(app.session.focus_id(), Some(block), "{name}");

			// A hub too old to say that it holds the text.
			app.session.focus(first);
			let link = Link { file, written: name.to_owned(), line: None, col: None };
			go(&mut app, first, link, Where::Default, NO_ROUTES, Err(Error::NotFound), false);
			assert!(!palette::is_open(&app), "{name}: the text is here");
			assert_eq!(app.session.focus_id(), Some(block), "{name}");
		}
	}

	#[test]
	fn a_link_to_a_deleted_file_opens_unsaved_text_only_the_hub_has() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let first = app.session.focused().expect("a pane").id;

		// Restored from its journal.
		let here = root.join("src/a.rs");
		let journals = root.join("buffers");
		let hub = Arc::new(Hub::start(Some(journals.clone())).expect("a hub"));
		let mut other = Files::new();
		other.in_process(LOCAL, &hub);
		type_elsewhere(&mut other, LOCAL, &here);
		drop((other, hub));
		std::fs::remove_file(&here).expect("the file");
		app.files
			.serve_local(&Arc::new(Hub::start(Some(journals)).expect("a hub")));
		shows_unsaved(&mut app, LOCAL, &here);

		// Of another window, on another host.
		let there = root.join("old/b.rs");
		let host = attach(&mut app, &root, wire::VERSION);
		let (client, _welcome) =
			Client::connect_to(&crate::daemon::private_socket(&root)).expect("another window");
		let mut other = Files::new();
		other.connect(host, &client);
		type_elsewhere(&mut other, host, &there);
		std::fs::remove_file(&there).expect("the file");
		app.session.focus(first);
		shows_unsaved(&mut app, host, &there);
	}

	#[test]
	fn a_link_to_a_missing_file_lists_files_with_its_name() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		follows_links(&mut app, LOCAL, &root);
	}

	#[test]
	fn a_file_url_is_looked_at_where_it_opens() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		std::fs::create_dir_all(root.join("far/deep")).expect("folders");
		std::fs::write(root.join("far/c.rs"), "").expect("the file behind the symlink");
		std::os::unix::fs::symlink("far/deep", root.join("near")).expect("a symlink");
		let pane = app.session.focused().expect("a pane").id;

		// Its folder went, as a compiler's build folder does.
		let here = root.join("src/a.rs");
		let url = format!("file://{}/none/../src/a.rs", root.display());
		crate::view::follow_link(&mut app, pane, &url, stencil_ui::Modifiers::default(), true);
		assert!(!palette::is_open(&app), "the file is there");
		assert!(opened(&app, LOCAL, &here));

		let host = attach(&mut app, &root, wire::VERSION);
		app.session.focus(pane);
		app.session.pane_mut(pane).expect("a pane").dir.path = root.clone();
		click(&mut app, host, &root.join("none/../src/a.rs"));
		until(&mut app, "the file", |app| opened(app, host, &here));

		// Another machine's symlinks are not followed for a `..`.
		app.session.focus(pane);
		click(&mut app, host, &root.join("near/../c.rs"));
		until(&mut app, "the look", |app| app.lost.link.is_some() && !app.lost.searching());
		assert!(!opened(&app, host, &root.join("c.rs")), "no new file in its place");
	}

	#[test]
	fn a_link_below_what_is_a_file_now_is_looked_for() {
		let (dir, mut app) = tern();
		let gone = dir.path().join("src/a.rs/b.rs");
		click(&mut app, LOCAL, &gone);
		until(&mut app, "the look", |app| app.lost.link.is_some() && !app.lost.searching());
		assert_eq!(listed(&app).len(), 2);
		assert!(!opened(&app, LOCAL, &gone));
	}

	#[test]
	fn a_listed_file_that_went_since_does_not_open_as_a_new_one() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		click(&mut app, LOCAL, &root.join("b.rs"));
		until(&mut app, "the look", |app| app.lost.link.is_some() && !app.lost.searching());
		let rows = palette::find(&mut app, palette::Scope::Missing, "new");
		std::fs::remove_file(root.join("new/b.rs")).expect("the file");
		palette::run_found(&mut app, &rows[0], "new");
		let file = FileRef { host: LOCAL, path: root.join("new/b.rs") };
		let [shown] = app.session.blocks_showing(&file)[..] else {
			panic!("one block");
		};
		until(&mut app, "an answer", |app| {
			matches!(app.files.load_of(shown), Some(Load::Ready | Load::Failed(_)))
		});
		assert!(!loaded(&app, shown), "an empty new file");
	}

	#[test]
	fn a_link_on_a_remote_host_is_looked_for_there() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let host = attach(&mut app, &root, wire::VERSION);
		let pane = app.session.focused().expect("a pane").id;
		app.session.pane_mut(pane).expect("a pane").dir.path = root.clone();
		follows_links(&mut app, host, &root);
	}

	#[test]
	fn a_folder_link_below_a_remote_home_shows_the_folder() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let host = attach(&mut app, &root, wire::VERSION);
		// Up to `/`, where a further `..` stays.
		let link = format!("~{}{}/src", "/..".repeat(32), root.display());
		click(&mut app, host, Path::new(&link));
		until(&mut app, "the answer", |app| !waiting(app));
		let shown = app.session.files.root().expect("a folder shows");
		assert_eq!((shown.key.host, &shown.key.path), (host, &root.join("src")));
	}

	#[test]
	fn files_on_a_windows_host_are_listed_with_their_folders() {
		let (_dir, mut app) = tern();
		let near = |path: &str, root: &str| crate::files::wire::Near {
			path: path.to_owned(),
			root: root.to_owned(),
		};
		let shop = r"C:\w\shop";
		let file = FileRef { host: 3, path: Path::new(r"C:\w\shop\b.rs").to_path_buf() };
		app.lost.link = Some(Link { file, written: "b.rs".to_owned(), line: None, col: None });
		app.lost.found = Located {
			root: shop.to_owned(),
			near: vec![
				near(r"C:\w\shop\old\b.rs", shop),
				near(r"C:\w\shop\src\new\b.rs", shop),
				near(r"C:\w\tree\new\b.rs", r"C:\w\tree"),
			],
			..Located::default()
		};
		let mut listed = |query: &str| {
			let rows = palette::find(&mut app, palette::Scope::Missing, query);
			rows
				.into_iter()
				.map(|row| (row.label, row.sub))
				.collect::<Vec<_>>()
		};
		let row = |dir: &str| ("b.rs".to_owned(), dir.to_owned());
		assert_eq!(listed(""), [row("old/"), row("src/new/"), row("tree/new/")]);
		assert_eq!(listed("src/new"), [row("src/new/")]);
	}

	#[test]
	fn a_late_answer_opens_nothing_once_the_user_went_on() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let host = attach(&mut app, &root, wire::VERSION);
		let answered = |app: &mut Tern| {
			let deadline = Instant::now() + Duration::from_secs(10);
			while app.files.stats_waiting() > 0 {
				assert!(Instant::now() < deadline, "waited for the host");
				file::poll(app);
				std::thread::sleep(Duration::from_millis(2));
			}
			app.render();
		};
		let (here, gone) = (root.join("src/a.rs"), root.join("b.rs"));
		let first = app.session.focused().expect("a pane").id;

		// As the window hands them over, before the document hears of them.
		let press = |clicks| Event::PointerDown {
			pos: stencil_math::Vec2::new(1.0, 1.0),
			button: stencil_ui::PointerButton::Primary,
			clicks,
			pointer: stencil_ui::Pointer::default(),
			mods: stencil_ui::Modifiers::default(),
		};
		for (event, goes_on) in [(press(1), true), (Event::Text("a".into()), true), (press(2), false)]
		{
			click(&mut app, host, &gone);
			let _ = <Tern as stencil_window::App>::extensions::<Tern>().host_event(
				None,
				stencil_window::Lent::new(&mut app),
				event,
			);
			answered(&mut app);
			assert_eq!(palette::is_open(&app), !goes_on);
		}
		palette::close(&mut app);

		click(&mut app, host, &gone);
		click(&mut app, host, &here);
		answered(&mut app);
		until(&mut app, "the newer link's file", |app| opened(app, host, &here));
		assert!(!palette::is_open(&app), "a newer link was followed");

		app.session.focus(first);
		click(&mut app, host, &gone);
		let other = open(&mut app, &root.join("new/b.rs"));
		answered(&mut app);
		assert!(!palette::is_open(&app));
		assert_eq!(app.session.focus_id(), Some(other), "the focus stays where the user took it");
	}

	#[cfg(desktop)]
	#[test]
	fn plugins_take_links_to_nothing_and_to_folders_first() {
		const TAKES: &str = r#"
			local tern = require("tern")
			tern.route.open(function(req)
				if req.origin ~= "link" then return nil end
				if string.find(req.path, "elsewhere") then
					return { path = string.gsub(req.path, "elsewhere", "src/a.rs") }
				end
				if string.find(req.path, "mine") then return { handled = true } end
			end)
		"#;
		let (dir, mut app) = tern();
		let plugin = tempfile::tempdir().expect("a folder");
		app.render();
		crate::plugins::load_entry(&mut app, plugin.path(), "taker", TAKES);
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		let pane = app.session.focused().expect("a pane").id;
		let lead = |app: &mut Tern, name: &str, routes: Routes, kind| {
			let file = FileRef { host: LOCAL, path: root.join(name) };
			let link = Link { file, written: name.to_owned(), line: None, col: None };
			go(app, pane, link, Where::Default, routes, kind, false);
		};
		let all = Routes { file: true, folder: true, missing: true };
		let nothing = || Err(Error::NotFound);

		lead(&mut app, "mine.rs", all, nothing());
		assert!(!palette::is_open(&app), "the plugin has it");
		lead(&mut app, "mine", all, Ok(EntryKind::Dir));
		let shown = app.session.files.root().map(|r| r.key.path.clone());
		assert_ne!(shown, Some(root.join("mine")), "the plugin has the folder too");
		lead(&mut app, "elsewhere", all, nothing());
		assert!(opened(&app, LOCAL, &root.join("src/a.rs")), "the plugin's file opens");
		assert!(!palette::is_open(&app));
		lead(&mut app, "mine.rs", NO_ROUTES, nothing());
		assert!(palette::is_open(&app), "not asked: looked for");
		palette::close(&mut app);
		lead(&mut app, "b.rs", all, nothing());
		assert!(palette::is_open(&app), "no plugin wants it: looked for");
	}

	#[test]
	fn a_host_too_old_to_look_says_the_file_is_not_there() {
		let (dir, mut app) = tern();
		let root = dunce::canonicalize(dir.path()).expect("a folder");
		// Levels name one feature each: a daemon of the last one before does not
		// know the request.
		const { assert!(wire::SURFACE_CHUNKS_LEVEL < wire::LOCATE_LEVEL) };
		let host = attach(&mut app, &root, wire::LOCATE_LEVEL - 1);
		let gone = root.join("b.rs");
		click(&mut app, host, &gone);
		until(&mut app, "the toast", |app| {
			app.ui
				.query_all(".toast")
				.is_ok_and(|toasts| !toasts.is_empty())
		});
		assert!(!palette::is_open(&app));
		assert!(!app.lost.searching(), "the host, which would answer, was not asked");
		assert!(!opened(&app, host, &gone), "no new file in its place");
		let here = root.join("src/a.rs");
		click(&mut app, host, &here);
		until(&mut app, "the file", |app| opened(app, host, &here));
	}
}
