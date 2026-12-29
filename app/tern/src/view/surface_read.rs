//! File reads and stats a surface view asks of the window
//! ([`Output::ReadFile`], [`Output::StatFile`]).
//!
//! Reads are a full-screen diff's unchanged lines (`tern_surface::page`),
//! a peek at a file's text, a link's hover preview (its first bytes alone).
//! Each takes the file through its machine's hub ([`file::fetch_range`]),
//! resolved against the pane's working directory as a `media` node's path is
//! ([`surface_media::place`]; a `file://` URL as ⌘-click reads it), and goes
//! back to the view that asked as UTF-8 text, or why not
//! ([`View::file_read`]). A stat asks the hub what a link's path is, for the
//! icon the link wears and to dim one that leads nowhere
//! ([`View::file_stat`]). The hub then follows the path, so the view hears of
//! a file that goes (also by a rename) or comes back, until it drops the stat
//! ([`unstat`]). Once the pane works elsewhere, a path that names another file
//! from there is looked at anew ([`look_from_new_places`]).
//!
//! [`Output::ReadFile`]: tern_surface::Output::ReadFile
//! [`Output::StatFile`]: tern_surface::Output::StatFile
//! [`View::file_read`]: tern_surface::View::file_read
//! [`View::file_stat`]: tern_surface::View::file_stat

use std::path::PathBuf;

use stencil_hash::HashMap;
use stencil_i18n::tr;
use stencil_term::SurfaceId;
use tern_surface::{FileKind, ReadId};

use super::{Tern, file, surface_media};
use crate::{
	files::wire::{self, EntryKind},
	session::{file::FileRef, hosts::HostId},
};

/// What a read's fetch key starts with. A read goes under the pane that
/// asked ([`file::fetch_bytes`] keeps answers only for blocks that are
/// panes), beside the pane's other reads (its images), so it takes back
/// only the keys it gave ([`file::fetched_bytes_under`]).
const KEY: &str = "surface-read:";

/// The reads under way.
#[derive(Default)]
pub struct SurfaceReads {
	/// Each read: its fetch key and who asked.
	asked:  Vec<Asked>,
	/// The last fetch key or look ([`Stated::look`]) given.
	last:   u64,
	/// The stats whose paths the views still draw links to.
	stats:  Vec<Stated>,
	/// The place each pane's stats are resolved from; `None` while its host is
	/// not attached.
	places: HashMap<u64, Option<Place>>,
}

/// The host and directory a pane's links resolve from
/// ([`surface_media::place`]).
type Place = (HostId, PathBuf);

/// The most paths followed for one surface; more are only looked at once.
const MAX_FOLLOWED: usize = 256;

/// A stat a view wants to stay current.
struct Stated {
	pane:    u64,
	surface: SurfaceId,
	id:      ReadId,
	/// The path as the link writes it.
	path:    String,
	/// The look at the path under way or answered last; an answer to an
	/// earlier one, from where the pane worked before, is dropped.
	look:    u64,
	/// What the path names, once it was looked at.
	file:    Option<FileRef>,
	/// The hub follows the path under this ticket, once it was looked at.
	follow:  Option<u64>,
	/// What the view was told last.
	told:    Option<FileKind>,
}

/// What a hub's answer to a stat says: only a path it looked for and did not
/// find is missing, unless it holds text for it (`held`), which a click opens.
const fn kind_of(stat: &Result<wire::Stat, wire::Error>, held: bool) -> FileKind {
	match stat {
		Ok(wire::Stat { kind: EntryKind::Dir, .. }) => FileKind::Dir,
		Ok(_) => FileKind::File,
		Err(wire::Error::NotFound) if held => FileKind::File,
		Err(wire::Error::NotFound) => FileKind::Missing,
		Err(_) => FileKind::Unknown,
	}
}

/// A read under way: the fetch's key, surface `surface` of pane `pane` that
/// asked under `id`, and the most bytes it reads.
struct Asked {
	key:     String,
	pane:    u64,
	surface: SurfaceId,
	id:      ReadId,
	limit:   Option<u64>,
}

/// The file `path` names for pane `pane`: a `file://` URL decoded, any other
/// path from the pane's working directory, on the pane's machine.
fn file_of(app: &Tern, pane: u64, path: &str) -> Result<file::HubPath, String> {
	let (host, cwd) = surface_media::place(app, pane)?;
	Ok(file::HubPath::at(host, path, cwd))
}

/// What link target `written` names from `place`, as a click on it reads it.
fn link_from(place: Option<&Place>, written: &str) -> Option<file::HubPath> {
	let (host, cwd) = place?;
	Some(file::HubPath::clicked(*host, written, cwd.clone()))
}

/// Most names go straight to the hub. If local resolution must run first,
/// keep the original pane's directory and request id, not its later focus.
fn submit(
	app: &mut Tern,
	pane: u64,
	surface: SurfaceId,
	id: ReadId,
	path: file::HubPath,
	send: impl FnOnce(&mut Tern, &FileRef) + 'static,
) {
	match path {
		file::HubPath::Ready(file) => send(app, &file),
		file::HubPath::Resolve(path) => file::worker_io(
			app,
			file::ReadOwner::Viewer(pane),
			move || file::HubPath::resolve(&path),
			move |app, file| {
				if app.session.pane(pane).is_some()
					&& app
						.stage
						.surfaces(pane)
						.is_some_and(|views| views.mounts(surface))
				{
					send(app, &file);
				} else {
					app.surface_reads.asked.retain(|a| a.id != id);
				}
			},
		),
	}
}

/// Reads file `path` (at most `limit` bytes of it) for read `id` of surface
/// `surface` of pane `pane`.
pub fn ask(
	app: &mut Tern,
	pane: u64,
	surface: SurfaceId,
	id: ReadId,
	path: &str,
	limit: Option<u64>,
) {
	let file = match file_of(app, pane, path) {
		Ok(file) => file,
		Err(why) => {
			if give(app, pane, surface, id, Err(why)) {
				app.render();
			}
			return;
		},
	};
	let reads = &mut app.surface_reads;
	reads.last += 1;
	let key = format!("{KEY}{}", reads.last);
	reads
		.asked
		.push(Asked { key: key.clone(), pane, surface, id, limit });
	submit(app, pane, surface, id, file, move |app, file| {
		tracing::debug!(pane, path = %file.path.display(), "surface file read asked");
		file::fetch_range(app, pane, file, 0..limit.unwrap_or(u64::MAX), key);
	});
}

/// Asks what `path` is for stat `id` of surface `surface` of pane `pane`.
pub fn stat(app: &mut Tern, pane: u64, surface: SurfaceId, id: ReadId, path: &str) {
	let place = surface_media::place(app, pane).ok();
	let was = app.surface_reads.places.get(&pane);
	// All of a pane's stats are resolved from one place.
	let mut heard = was.is_some_and(|was| *was != place) && look_from_new_places(app);
	let reads = &mut app.surface_reads;
	reads.stats.push(Stated {
		pane,
		surface,
		id,
		path: path.to_owned(),
		look: 0,
		file: None,
		follow: None,
		told: None,
	});
	reads.places.entry(pane).or_insert_with(|| place.clone());
	heard |= look(app, id, place.as_ref());
	if heard {
		app.render();
	}
}

/// Looks at what stat `id`'s path names from `place`, in place of what it
/// named before; whether its view heard something new already.
fn look(app: &mut Tern, id: ReadId, place: Option<&Place>) -> bool {
	let reads = &mut app.surface_reads;
	let Some(stated) = reads.stats.iter_mut().find(|s| s.id == id) else {
		return false;
	};
	reads.last += 1;
	let look = reads.last;
	stated.look = look;
	stated.file = None;
	let file = link_from(place, &stated.path);
	// What was missing where the pane worked before may be here.
	let unknown = file.is_none() || stated.told == Some(FileKind::Missing);
	if unknown {
		stated.told = Some(FileKind::Unknown);
	}
	let (pane, surface) = (stated.pane, stated.surface);
	if let Some(ticket) = stated.follow.take() {
		file::unfollow_path(app, ticket);
	}
	let heard = unknown && give_stat(app, pane, surface, id, FileKind::Unknown);
	let Some(file) = file else {
		return heard;
	};
	// `file::poll` already runs one coalesced `app.render()` after draining all
	// stat replies in the batch; avoid triggering a full `view_render` per
	// reply.
	submit(app, pane, surface, id, file, move |app, file| {
		let asked = file.clone();
		file::stat_path(app, file, move |app, looked| {
			let kind = kind_of(&looked.stat, looked.held || file::holds_text(app, &asked));
			let stats = &mut app.surface_reads.stats;
			let Some(stated) = stats.iter_mut().find(|s| s.look == look) else {
				return;
			};
			stated.told = Some(kind);
			stated.file = Some(asked);
			if kind == FileKind::Missing {
				check_folder(app, look);
			} else {
				follow(app, look);
			}
			give_stat(app, pane, surface, id, kind);
		});
	});
	heard
}

/// Looks again at the paths of panes that work elsewhere now, where they name
/// another file from there; whether a view heard something new already.
fn look_from_new_places(app: &mut Tern) -> bool {
	let moved: Vec<(u64, Option<Place>)> = app
		.surface_reads
		.places
		.iter()
		.filter_map(|(&pane, was)| {
			let now = surface_media::place(app, pane).ok();
			(now != *was).then_some((pane, now))
		})
		.collect();
	let mut heard = false;
	for (pane, now) in moved {
		let reads = &mut app.surface_reads;
		let was = reads.places.insert(pane, now.clone()).flatten();
		let again: Vec<ReadId> = reads
			.stats
			.iter()
			.filter(|s| {
				s.pane == pane && link_from(was.as_ref(), &s.path) != link_from(now.as_ref(), &s.path)
			})
			.map(|s| s.id)
			.collect();
		for id in again {
			heard |= look(app, id, now.as_ref());
		}
	}
	heard
}

/// Has the hub follow the path of look `look`, unless it does or its surface
/// has [`MAX_FOLLOWED`].
fn follow(app: &mut Tern, look: u64) {
	let stats = &app.surface_reads.stats;
	let Some(stated) = stats.iter().find(|s| s.look == look) else {
		return;
	};
	let of = |s: &&Stated| s.pane == stated.pane && s.surface == stated.surface;
	let followed = stats
		.iter()
		.filter(of)
		.filter(|s| s.follow.is_some())
		.count();
	let Some(file) = stated
		.file
		.clone()
		.filter(|_| stated.follow.is_none() && followed < MAX_FOLLOWED)
	else {
		return;
	};
	let ticket = file::follow_path(app, &file);
	let stats = &mut app.surface_reads.stats;
	if let Some(stated) = stats.iter_mut().find(|s| s.look == look) {
		stated.follow = Some(ticket);
	}
}

/// Follows the path of look `look`, where nothing is, only while its folder is
/// there: without one to watch, the hub would look at it every second. The
/// next stat of it, after the chat's turn, looks again.
fn check_folder(app: &mut Tern, look: u64) {
	let folder = app
		.surface_reads
		.stats
		.iter()
		.find(|s| s.look == look)
		.and_then(|s| s.file.as_ref())
		.and_then(|file| {
			let path = crate::pathlink::parent(&file.path)?.to_path_buf();
			Some(FileRef { host: file.host, path })
		});
	let Some(folder) = folder else {
		return;
	};
	file::stat(app, &folder, move |app, stat| {
		if kind_of(&stat, false) == FileKind::Dir {
			follow(app, look);
			return;
		}
		let stats = &mut app.surface_reads.stats;
		let ticket = stats
			.iter_mut()
			.find(|s| s.look == look)
			.filter(|s| s.told == Some(FileKind::Missing))
			.and_then(|s| s.follow.take());
		if let Some(ticket) = ticket {
			file::unfollow_path(app, ticket);
		}
	});
}

/// The view draws no link to stat `id`'s path any more.
pub fn unstat(app: &mut Tern, id: ReadId) {
	drop_stats(app, |s| s.id == id);
}

/// Surface `surface` of pane `pane` is gone, and its links with it.
pub fn forget(app: &mut Tern, pane: u64, surface: SurfaceId) {
	drop_stats(app, |s| s.pane == pane && s.surface == surface);
}

fn drop_stats(app: &mut Tern, gone: impl Fn(&Stated) -> bool) {
	let SurfaceReads { stats, places, .. } = &mut app.surface_reads;
	let dropped: Vec<Stated> = stats.extract_if(.., |s| gone(s)).collect();
	if !dropped.is_empty() {
		places.retain(|&pane, _| stats.iter().any(|s| s.pane == pane));
	}
	for ticket in dropped.into_iter().filter_map(|s| s.follow) {
		file::unfollow_path(app, ticket);
	}
}

/// Takes what the path followed under `ticket` is now (`held`: nothing, but
/// its hub holds text for it): whether a view heard something new; `None` when
/// nothing of a surface follows it.
pub fn followed(
	app: &mut Tern,
	ticket: u64,
	stat: &Result<wire::Stat, wire::Error>,
	held: bool,
) -> Option<bool> {
	let stats = &app.surface_reads.stats;
	let at = stats.iter().position(|s| s.follow == Some(ticket))?;
	let file = stats[at].file.as_ref();
	let kind = kind_of(stat, held || file.is_some_and(|file| file::holds_text(app, file)));
	let stated = &mut app.surface_reads.stats[at];
	if stated.told.replace(kind) == Some(kind) {
		return Some(false);
	}
	let (pane, surface, id, look) = (stated.pane, stated.surface, stated.id, stated.look);
	if kind == FileKind::Missing {
		check_folder(app, look);
	}
	give_stat(app, pane, surface, id, kind);
	Some(true)
}

/// The hub went on from the path followed under `ticket` to where a rename
/// put its file: follows the path anew, for the link still names it. False
/// when nothing of a surface follows it.
pub fn moved(app: &mut Tern, ticket: u64) -> bool {
	let stats = &mut app.surface_reads.stats;
	let Some(stated) = stats.iter_mut().find(|s| s.follow == Some(ticket)) else {
		return false;
	};
	stated.follow = None;
	let (look, told) = (stated.look, stated.told);
	file::unfollow_path(app, ticket);
	if told == Some(FileKind::Missing) {
		check_folder(app, look);
	} else {
		follow(app, look);
	}
	true
}

/// Hands stat `id`'s answer to surface `surface` of pane `pane`; whether its
/// view is still there.
fn give_stat(app: &mut Tern, pane: u64, surface: SurfaceId, id: ReadId, kind: FileKind) -> bool {
	app.stage
		.surfaces_only_mut(pane)
		.is_some_and(|views| views.file_stat(surface, id, kind))
}

/// Whether every read asked came back (`media wait` waits for it).
pub const fn settled(app: &Tern) -> bool {
	app.surface_reads.asked.is_empty()
}

/// Gives the views the reads that ended, and looks at their links' paths from
/// where their panes work now.
pub fn poll(app: &mut Tern) {
	let shut: Vec<u64> = app
		.surface_reads
		.stats
		.iter()
		.map(|s| s.pane)
		.filter(|&pane| app.session.pane(pane).is_none())
		.collect();
	if !shut.is_empty() {
		drop_stats(app, |s| shut.contains(&s.pane));
	}
	let mut changed = look_from_new_places(app);
	// A closed pane's reads end unanswered: their views went with it.
	let Tern { session, surface_reads, .. } = &mut *app;
	surface_reads
		.asked
		.retain(|a| session.pane(a.pane).is_some());
	let mut panes: Vec<u64> = surface_reads.asked.iter().map(|a| a.pane).collect();
	panes.sort_unstable();
	panes.dedup();
	for pane in panes {
		for (key, fetched) in file::fetched_bytes_under(app, pane, KEY) {
			let Some(at) = app.surface_reads.asked.iter().position(|a| a.key == key) else {
				continue;
			};
			let Asked { surface, id, limit, .. } = app.surface_reads.asked.swap_remove(at);
			tracing::debug!(pane, read = fetched.is_ok(), "surface file read ended");
			let text = fetched.and_then(|bytes| {
				// A read cut short ends at its last whole line.
				let whole = match limit {
					Some(limit) if u64::try_from(bytes.len()).is_ok_and(|n| n >= limit) => bytes
						.iter()
						.rposition(|&b| b == b'\n')
						.map_or(&bytes[..0], |end| &bytes[..=end]),
					_ => &bytes[..],
				};
				String::from_utf8(whole.to_vec())
					.map_err(|_| tr!("stage.surface_read.it_is_not_text").into_owned())
			});
			changed |= give(app, pane, surface, id, text);
		}
	}
	if changed {
		app.render_heard();
	}
}

/// Hands read `id`'s answer to surface `surface` of pane `pane`, when its
/// view is still there.
fn give(
	app: &mut Tern,
	pane: u64,
	surface: SurfaceId,
	id: ReadId,
	text: Result<String, String>,
) -> bool {
	app.stage
		.surfaces_only_mut(pane)
		.is_some_and(|views| views.file_read(surface, id, text))
}

#[cfg(test)]
mod tests {
	use std::path::Path;

	use super::{FileRef, file::HubPath};
	use crate::session::hosts::HostId;

	fn resolved(path: HubPath) -> FileRef {
		match path {
			HubPath::Ready(file) => file,
			HubPath::Resolve(path) => HubPath::resolve(&path),
		}
	}

	fn requested(host: HostId, cwd: &Path, path: &str) -> FileRef {
		resolved(HubPath::at(host, path, cwd.to_owned()))
	}

	#[test]
	fn remote_links_stay_on_the_panes_host() {
		let cwd = Path::new("/work/docs");
		for (written, expected) in [
			("../src/lib.rs", "/work/src/lib.rs"),
			("~/project/../../shared", "~/../shared"),
			("file://box/home/me/a%20b#L3", "/home/me/a b"),
		] {
			let file = requested(3, cwd, written);
			assert_eq!(file.host, 3);
			assert_eq!(file.path, Path::new(expected));
		}
	}

	/// Whatever machine the client is: a Mac reads `C:\x\y` as one name.
	#[test]
	fn a_link_on_a_windows_host_is_looked_up_where_a_click_opens_it() {
		let place = (3, Path::new(r"C:\Users\me\proj").to_path_buf());
		for (written, expected) in [
			("../lib/x.rs", r"C:\Users\me\lib\x.rs"),
			(r"..\lib\x.rs", r"C:\Users\me\lib\x.rs"),
			("./src/../x.rs", r"C:\Users\me\proj\x.rs"),
			("D:/a/../x.rs", r"D:\x.rs"),
			("~/../x.rs", "~/../x.rs"),
			("file:///C:/Users/me/x.rs", "C:/Users/me/x.rs"),
		] {
			let file = resolved(super::link_from(Some(&place), written).expect("a place"));
			assert_eq!((file.host, file.path.as_path()), (3, Path::new(expected)), "{written}");
		}
	}

	#[cfg(unix)]
	#[test]
	fn a_link_out_of_a_symlink_is_looked_up_where_a_click_opens_it() {
		let dir = tempfile::tempdir().expect("a folder");
		let root = dir.path().canonicalize().expect("its path");
		std::fs::create_dir_all(root.join("far/deep")).expect("folders");
		std::os::unix::fs::symlink(root.join("far/deep"), root.join("near")).expect("a symlink");
		std::fs::write(root.join("a.rs"), "").expect("the file a click opens");
		std::fs::write(root.join("far/a.rs"), "").expect("the file behind the symlink");
		let local = crate::session::hosts::LOCAL;
		let asked = |written: &str| {
			let place = (local, root.clone());
			resolved(super::link_from(Some(&place), written).expect("a place")).path
		};
		let mut clicked = std::path::PathBuf::new();
		crate::pathlink::resolve(&mut clicked, "near/../a.rs", &root, Path::new("/home/me"));
		assert_eq!(clicked, root.join("a.rs"));
		assert_eq!(asked("near/../a.rs"), clicked);
		let url = format!("file://{}/near/../a.rs", root.display());
		let (clicked, ..) = super::file::file_url(&url, local, &root).expect("a file");
		assert_eq!(asked(&url), clicked.canonicalize().expect("it is there"));
	}

	/// The chat standing in for the session's becomes a page of its own when
	/// that one ends: another view draws it, and what the first one's links
	/// asked about ends with it.
	#[test]
	fn a_view_mounted_anew_takes_over_what_its_links_ask_about() {
		use serde_json::{Value, json};
		use stencil_window::Doc as _;

		use crate::{
			session::{Session, tests::heard_pane},
			settings::Settings,
			view::Tern,
		};

		let settings = Settings { shell: String::from("/bin/sh"), ..Settings::default() };
		let mut app = Tern::new(Session::new(settings, std::env::temp_dir(), true));
		app.session.set_wake(stencil_thread::Wake::Noop);
		app.ui.set_viewport(1280.0, 800.0, 1.0);
		let pane = app.session.focus_id().unwrap();
		let (_inbox, _written) = heard_pane(&mut app.session, pane);
		let mut show = |messages: &[(&str, Value)]| {
			let term = app.session.pane_mut(pane).unwrap().term.as_mut().unwrap();
			for (verb, body) in messages {
				term
					.screen_mut()
					.feed(format!("\x1b_tsp;{verb};{body}\x1b\\").as_bytes());
			}
			for _ in 0..4 {
				app.render();
				let now = app.ui.now + 16.0;
				app.tick(now);
				stencil_window::update(&mut app, now);
				app.drain_deferred();
			}
			let mut ids: Vec<_> = app.surface_reads.stats.iter().map(|s| s.id).collect();
			ids.sort_unstable_by_key(|id| format!("{id:?}"));
			ids
		};
		let frame = |sf: &str| {
			let link = |id: &str| json!({"id": id, "k": "text", "p": {"spans": [{"t": id, "href": format!("src/{id}.rs")}]}});
			let dock =
				json!({"id": "dock", "k": "col", "c": [{"id": "d", "k": "text", "p": {"text": "d"}}]});
			json!({"sf": sf, "s": 1, "ops": [
				["add", "main", sf, null, {"id": "main", "k": "col", "c": [link("a"), link("b")]}],
				["add", "dock", sf, null, dock],
			]})
		};
		let first = show(&[
			("o", json!({"id": "s:1", "mode": "inline", "role": "omp.session"})),
			("o", json!({"id": "s:2", "mode": "screen", "inline": true, "role": "omp.session"})),
			("f", frame("s:2")),
		]);
		assert_eq!(first.len(), 2, "a path each");
		let then = show(&[("x", json!({"id": "s:1"}))]);
		assert_eq!(then.len(), 2, "only the new view's");
		assert!(then.iter().all(|id| !first.contains(id)), "another view asks");
	}

	#[cfg(unix)]
	#[test]
	fn parent_of_a_symlink_and_parent_of_a_missing_directory() {
		use crate::session::hosts::LOCAL;

		let dir = tempfile::tempdir().unwrap();
		let cwd = dir.path();
		std::fs::create_dir_all(cwd.join("other/sub")).unwrap();
		std::os::unix::fs::symlink("other/sub", cwd.join("link")).unwrap();
		std::fs::write(cwd.join("a"), b"here").unwrap();
		std::fs::write(cwd.join("other/a"), b"there").unwrap();
		let read = |path| std::fs::read(requested(LOCAL, cwd, path).path).unwrap();
		assert_eq!(read("link/../a"), b"there");
		assert_eq!(read("missing/../a"), b"here");
	}

	/// A window whose chat says `text`, working in the folder.
	#[cfg(unix)]
	fn chat(text: &str) -> (tempfile::TempDir, super::Tern) {
		let (dir, mut app) = crate::view::lost::tests::tern();
		app.session.set_wake(stencil_thread::Wake::Noop);
		app.render();
		let pane = app.session.focus_id().expect("a pane");
		let (_inbox, _written) = crate::session::tests::heard_pane(&mut app.session, pane);
		let ops = serde_json::json!([["add", "main", "s1", null, {"id": "main", "k": "col", "c": [
			{"id": "a", "k": "md", "p": {"text": text}}]}]]);
		let frame = format!(
			"\x1b_tsp;o;{{\"id\":\"s1\",\"mode\":\"inline\"}}\x1b\\\x1b_tsp;f;{{\"sf\":\"s1\",\"s\":\
			 1,\"ops\":{ops}}}\x1b\\"
		);
		let p = app.session.pane_mut(pane).expect("the pane");
		p.term
			.as_mut()
			.expect("a terminal")
			.screen_mut()
			.feed(frame.as_bytes());
		(dir, app)
	}

	/// Runs `app`'s frames until `done`.
	#[cfg(unix)]
	fn until(app: &mut super::Tern, what: &str, done: &dyn Fn(&super::Tern) -> bool) {
		use std::time::{Duration, Instant};

		use stencil_window::Doc;

		let deadline = Instant::now() + Duration::from_secs(10);
		while !done(app) || app.files.stats_waiting() > 0 {
			assert!(Instant::now() < deadline, "waited for {what}");
			app.render();
			// A window's frame: its fit has the views ask about their links.
			app.ui.begin_layout_batch();
			app.ui.update(app.ui.now + 16.0);
			stencil_ui::finish_layout_with(
				app,
				|app| &mut app.ui,
				|app| {
					let now = app.ui.now;
					app.fit(now);
				},
			);
			app.drain_deferred();
			super::file::poll(app);
			super::poll(app);
			std::thread::sleep(Duration::from_millis(2));
		}
	}

	/// What the chat was told of the link to `name`, and whether the hub
	/// follows it.
	#[cfg(unix)]
	fn told(app: &super::Tern, name: &str) -> Option<(super::FileKind, bool)> {
		let stats = &app.surface_reads.stats;
		let stated = stats
			.iter()
			.find(|s| s.file.as_ref().is_some_and(|f| f.path.ends_with(name)));
		stated.and_then(|s| Some((s.told?, s.follow.is_some())))
	}

	/// A chat links two files that are not there: one in a folder that is, one
	/// in a folder that is not.
	#[cfg(unix)]
	#[test]
	fn a_missing_path_is_followed_only_while_its_folder_is_there() {
		use super::FileKind;

		let (dir, mut app) = chat("[near](src/gone.rs) and [far](none/gone.rs)");
		until(&mut app, "both answers", &|app| {
			["src/gone.rs", "none/gone.rs"]
				.iter()
				.all(|name| told(app, name).is_some())
		});
		assert_eq!(told(&app, "src/gone.rs"), Some((FileKind::Missing, true)));
		assert_eq!(
			told(&app, "none/gone.rs"),
			Some((FileKind::Missing, false)),
			"the hub would look at it every second"
		);

		// It comes, then goes together with its folder.
		std::fs::write(dir.path().join("src/gone.rs"), "x").expect("the file");
		until(&mut app, "the file", &|app| told(app, "src/gone.rs") == Some((FileKind::File, true)));
		std::fs::remove_dir_all(dir.path().join("src")).expect("the folder");
		until(&mut app, "the file to go", &|app| {
			told(app, "src/gone.rs") == Some((FileKind::Missing, false))
		});
	}

	/// Its folder is `C:\none`, not the home folder an empty path names. The
	/// link is written as omp writes a drive path.
	#[cfg(unix)]
	#[test]
	fn a_missing_windows_path_is_not_followed_without_its_folder() {
		use super::FileKind;

		let (_dir, mut app) = chat(r"[x](/C:\none\x.rs)");
		until(&mut app, "the answer", &|app| told(app, r"C:\none\x.rs").is_some());
		assert_eq!(told(&app, r"C:\none\x.rs"), Some((FileKind::Missing, false)));
	}

	/// A shell under a chat that ended goes to another folder: a click opens
	/// what the link names from there.
	#[cfg(unix)]
	#[test]
	fn a_link_is_dimmed_by_what_it_names_from_where_the_pane_is_now() {
		use super::FileKind;

		let (dir, mut app) = chat("[b](b.rs) and [gone](gone.rs)");
		let pane = app.session.focus_id().expect("a pane");
		let dimmed = |app: &super::Tern| {
			let links = app.ui.query_all(".sf-dead").expect("a selector");
			links
				.into_iter()
				.map(|el| app.ui.text_content(el))
				.collect::<Vec<_>>()
		};
		until(&mut app, "both dimmed", &|app| dimmed(app) == ["b", "gone"]);
		let screen = app.session.pane_mut(pane).expect("the pane").term.as_mut();
		screen
			.expect("a terminal")
			.screen_mut()
			.feed(b"\x1b_tsp;x;{\"id\":\"s1\"}\x1b\\");
		app.render();
		until(&mut app, "the chat in the scrollback", &|app| dimmed(app) == ["b", "gone"]);

		app.session.pane_mut(pane).expect("the pane").dir.path = dir.path().join("new");
		until(&mut app, "the file there", &|app| {
			told(app, "new/b.rs") == Some((FileKind::File, true)) && dimmed(app) == ["gone"]
		});
		app.session.pane_mut(pane).expect("the pane").dir.path = dir.path().to_path_buf();
		until(&mut app, "both dimmed again", &|app| dimmed(app) == ["b", "gone"]);
	}

	/// A click shows the text a block still has of a deleted file.
	#[cfg(unix)]
	#[test]
	fn a_link_to_a_deleted_file_is_dimmed_once_no_block_has_its_text() {
		use super::FileKind;
		use crate::view::file::{Open, Where, close_pane, open};

		let (dir, mut app) = chat("[a](src/a.rs) and [n](src/n.rs)");
		let root = dir.path().canonicalize().expect("a folder");
		let is = |app: &super::Tern, name: &str, kind| told(app, name) == Some((kind, true));
		until(&mut app, "the answers", &|app| {
			is(app, "a.rs", FileKind::File) && is(app, "n.rs", FileKind::Missing)
		});
		let file = FileRef::local(root.join("src/a.rs"));
		let shown = open(&mut app, Open::new(file.clone(), Where::Default)).expect("a block");
		until(&mut app, "its text", &|app| super::file::open_text(app, &file).is_some());
		std::fs::remove_file(&file.path).expect("the file");
		until(&mut app, "the block to hear", &|app| super::file::bar_name(app, shown) == "deleted");
		assert!(is(&app, "a.rs", FileKind::File), "a click shows the block");
		assert!(close_pane(&mut app, shown));
		until(&mut app, "the link to dim", &|app| is(app, "a.rs", FileKind::Missing));

		// A new file not saved yet counts from its first text on.
		let new = FileRef::local(root.join("src/n.rs"));
		let block = open(&mut app, Open::new(new.clone(), Where::Default)).expect("a block");
		let text = super::file::open_document(&mut app, block, &new, true);
		super::file::replace_document(&mut app, text, "typed\n");
		until(&mut app, "the link to light", &|app| is(app, "n.rs", FileKind::File));
		super::file::replace_document(&mut app, text, "");
		until(&mut app, "the link to dim again", &|app| is(app, "n.rs", FileKind::Missing));
	}

	/// Buffers go along with a file Tern renames; a link still names the old
	/// path.
	#[cfg(unix)]
	#[test]
	fn a_link_to_a_file_renamed_in_tern_leads_nowhere() {
		use super::FileKind;

		let (dir, mut app) = chat("[old](src/old.rs)");
		let [old, new] = ["src/old.rs", "src/new.rs"].map(|name| dir.path().join(name));
		std::fs::write(&old, "x").expect("the file");
		until(&mut app, "the file", &|app| told(app, "old.rs") == Some((FileKind::File, true)));
		std::fs::rename(&old, &new).expect("a rename");
		super::file::moved(&mut app, &FileRef::local(&old), &FileRef::local(&new));
		until(&mut app, "the file to go", &|app| {
			told(app, "old.rs") == Some((FileKind::Missing, true))
		});
		// The hub follows the old path, not the new one.
		std::fs::remove_file(&new).expect("the file");
		std::fs::write(&old, "y").expect("a file");
		until(&mut app, "a file at the old path", &|app| {
			told(app, "old.rs") == Some((FileKind::File, true))
		});
	}

	#[cfg(unix)]
	#[test]
	fn hub_stats_and_reads_the_alias_at_io_time() {
		use std::{os::unix::fs::symlink, sync::Arc, time::Duration};

		use crate::{
			files::{
				hub::{Access, Hub, Sink},
				wire::{Reply, Request},
			},
			session::hosts::LOCAL,
		};

		let dir = tempfile::tempdir().unwrap();
		let cwd = dir.path();
		let alias = cwd.join("alias");
		std::fs::write(cwd.join("before"), b"old").unwrap();
		std::fs::write(cwd.join("after"), b"current").unwrap();
		symlink("before", &alias).unwrap();
		let file = requested(LOCAL, cwd, "alias");
		// A file block still takes its canonical identity immediately.
		let block = super::file::resolve_at(LOCAL, &alias, || cwd.to_owned());
		std::fs::remove_file(&alias).unwrap();
		symlink("after", &alias).unwrap();
		assert_eq!(std::fs::read(block).unwrap(), b"old");

		let hub = Hub::start(None).unwrap();
		let (tx, rx) = flume::unbounded();
		let conn = hub.attach(
			Access::View,
			Sink::Values(Arc::new(move |reply| {
				tx.send(reply).unwrap();
			})),
		);
		let path = stencil_files::proto::path_string(&file.path);
		hub.request(conn, Request::Stat { id: 1, path: path.clone() });
		hub.request(conn, Request::Bytes { id: 2, path, offset: 0, len: 7 });
		let mut results = (None, None);
		for _ in 0..2 {
			match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
				Reply::Stat { id: 1, path, stat: Ok(_), .. } => results.0 = Some(path),
				Reply::Bytes { id: 2, bytes, .. } => results.1 = Some(bytes),
				other => panic!("unexpected reply: {other:?}"),
			}
		}
		assert_eq!(Path::new(&results.0.unwrap()), cwd.join("after").canonicalize().unwrap());
		assert_eq!(results.1.as_deref(), Some(&b"current"[..]));
	}
}
