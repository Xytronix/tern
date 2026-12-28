//! What becomes of the unsaved text of windows that leave a file, or come back
//! to it after their link was gone, end to end as in [`super::tests`].

use std::{
	path::{Path, PathBuf},
	sync::Arc,
	thread,
	time::{Duration, Instant},
};

use stencil_textbuf::Rope;

use super::{
	client::FileEvent,
	hub::{Access, Hub, Sink, WATCH_SETTLE},
	tests::{
		PATIENCE, Window, acks, draft, fixture, hub, hub_in, in_conflict, is_named, journals, rename,
		save, told,
	},
	wire::{Reply, Request, SaveFailure},
};
use crate::session::{file::FileRef, hosts::LOCAL};

/// Types `text` in front in `w`, and waits for the hub to have it.
fn type_known(w: &mut Window, text: &str) {
	let before = acks(w);
	w.type_at(0, text);
	w.until(|w| acks(w) > before);
}

/// Leaves the file in `w` with Don't Save.
fn dont_save(w: &mut Window) {
	w.files.discard(w.doc);
	w.files.close(w.doc);
}

/// The texts `w` was left with, to open as notes.
fn drafts(w: &Window) -> Vec<String> {
	w.heard
		.iter()
		.filter_map(|e| match e {
			FileEvent::Draft { text, .. } => Some(text.to_string()),
			_ => None,
		})
		.collect()
}

/// `base` with "mine " typed in window A, which then lost its link, and
/// dropped by Don't Save in the other window.
fn dropped_while_away() -> (tempfile::TempDir, PathBuf, Arc<Hub>, Window) {
	let (dir, path) = fixture("d.txt", "base\n");
	let hub = hub();
	let (mut a, mut b) = (Window::open(&hub, &path), Window::open(&hub, &path));
	type_known(&mut a, "mine ");
	b.until(|w| w.text() == "mine base\n");
	a.files.disconnect(LOCAL);
	dont_save(&mut b);
	(dir, path, hub, a)
}

/// Don't Save in one window while another is away: the one away brings its
/// text back, into a buffer without unsaved text of its own.
#[test]
fn dont_save_spares_a_window_that_was_away() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut c = Window::open(&hub, &path);
	assert_eq!(c.text(), "base\n");
	a.files.in_process(LOCAL, &hub);
	a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { held: true, .. })));
	assert_eq!(a.text(), "mine base\n");
	c.until(|w| w.text() == "mine base\n");
	assert!(a.files.dirty(a.doc) && drafts(&a).is_empty());
}

/// Text given up without a link, in a buffer whose unsaved text others dropped
/// and typed in since: what is there now is not what was given up.
#[test]
fn text_given_up_while_away_leaves_what_was_typed_since() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut b = Window::open(&hub, &path);
	type_known(&mut b, "theirs ");
	b.files.disconnect(LOCAL);
	dont_save(&mut a);
	let doc = a.doc;
	a.files.in_process(LOCAL, &hub);
	a.until(|w| !w.files.dirty(doc));
	assert_eq!(Window::open(&hub, &path).text(), "theirs base\n");
}

/// A window that quit holds no text: Don't Save in the last one drops it.
#[test]
fn dont_save_after_a_window_quit_drops_the_text() {
	let (_dir, path, hub, a) = dropped_while_away();
	drop(a);
	assert_eq!(Window::open(&hub, &path).text(), "base\n");
}

/// Text typed since by someone else is never replaced by what a window that
/// was away brings back: that opens as one note, however often it returns.
#[test]
fn a_returning_text_never_replaces_unsaved_text_of_others() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut c = Window::open(&hub, &path);
	type_known(&mut c, "theirs ");
	a.files.in_process(LOCAL, &hub);
	assert_eq!(draft(&mut a), "mine base\n");
	a.files.disconnect(LOCAL);
	a.files.in_process(LOCAL, &hub);
	type_known(&mut c, "more ");
	a.until(|w| w.text() == "more theirs base\n");
	assert_eq!(c.text(), "more theirs base\n");
	assert_eq!(drafts(&a), ["mine base\n"]);
}

/// Someone types after the window asked for the file again and before its
/// text is back: that is seen as the text is weighed.
#[test]
fn text_typed_as_another_returns_is_kept() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut c = Window::open(&hub, &path);
	a.files.in_process(LOCAL, &hub);
	// Asked for, not heard: the text goes back once the window hears.
	thread::sleep(Duration::from_millis(50));
	type_known(&mut c, "theirs ");
	assert_eq!(draft(&mut a), "mine base\n");
	c.drive();
	assert_eq!(c.text(), "theirs base\n");
}

/// The answer to a text given back is lost, and someone types: asked again,
/// the hub knows it has that text, and no note opens.
#[test]
fn a_text_given_back_twice_is_taken_once() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut c = Window::open(&hub, &path);
	a.files.in_process(LOCAL, &hub);
	a.until(|w| {
		let loads = w
			.heard
			.iter()
			.filter(|e| matches!(e, FileEvent::Loaded { .. }));
		loads.count() == 2
	});
	c.until(|w| w.text() == "mine base\n");
	a.files.disconnect(LOCAL);
	type_known(&mut c, "theirs ");
	a.files.in_process(LOCAL, &hub);
	a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { .. })));
	assert_eq!(a.text(), "theirs mine base\n");
	assert!(drafts(&a).is_empty());
}

/// A window alone on its file types on while away: that goes in, and is no
/// one's to weigh.
#[test]
fn text_typed_alone_while_away_goes_in() {
	let (_dir, path) = fixture("e.txt", "base\n");
	let hub = hub();
	let mut a = Window::open(&hub, &path);
	type_known(&mut a, "one ");
	a.files.disconnect(LOCAL);
	a.type_at(0, "two ");
	a.files.in_process(LOCAL, &hub);
	a.until(|w| acks(w) == 2);
	assert_eq!(Window::open(&hub, &path).text(), "two one base\n");
	assert!(drafts(&a).is_empty());
}

/// The hub is replaced between Don't Save and the return: the newer text of
/// the window that was away still comes back, as a note when someone else
/// typed there first.
#[test]
fn text_comes_back_to_a_replaced_hub() {
	for typed in [false, true] {
		let (_dir, path, old, mut a) = dropped_while_away();
		a.type_at(0, "newer ");
		drop(old);
		let hub = hub();
		let mut c = Window::open(&hub, &path);
		if typed {
			type_known(&mut c, "theirs ");
		}
		a.files.in_process(LOCAL, &hub);
		a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { .. })));
		let (text, notes) = if typed {
			("theirs base\n", vec!["newer mine base\n"])
		} else {
			("newer mine base\n", Vec::new())
		};
		c.until(|w| w.text() == text);
		assert_eq!(a.text(), text);
		assert_eq!(drafts(&a), notes);
	}
}

/// The hub is replaced twice, nobody typing in between: what the window typed
/// after that still goes in, and another that was away all along has nothing
/// of its own to give back.
#[test]
fn text_comes_back_to_a_hub_replaced_twice() {
	let (dir, path) = fixture("d.txt", "base\n");
	let mut hub = hub_in(dir.path());
	let (mut a, mut b) = (Window::open(&hub, &path), Window::open(&hub, &path));
	type_known(&mut a, "mine ");
	b.until(|w| w.text() == "mine base\n");
	b.files.disconnect(LOCAL);
	let returned = |e: &FileEvent| matches!(e, FileEvent::Returned { held: true, .. });
	for typed in ["", "more "] {
		a.files.disconnect(LOCAL);
		drop(hub);
		if !typed.is_empty() {
			a.type_at(0, typed);
		}
		hub = hub_in(dir.path());
		a.heard.clear();
		a.files.in_process(LOCAL, &hub);
		a.until(|w| w.heard(|e| returned(e) || matches!(e, FileEvent::Draft { .. })));
		assert_eq!(drafts(&a), [""; 0]);
	}
	b.files.in_process(LOCAL, &hub);
	b.until(|w| w.heard(|e| returned(e) || matches!(e, FileEvent::Draft { .. })));
	assert_eq!(drafts(&b), [""; 0]);
	for w in [&mut a, &mut b] {
		w.until(|w| w.text() == "more mine base\n");
	}
}

/// The file was saved with other text before the window with the dropped text
/// returned: that goes in, in conflict in every window, and no save writes over
/// the file unless told to.
#[test]
fn a_returning_text_never_saves_over_a_file_saved_since() {
	for replaced in [false, true] {
		let (_dir, path, first, mut a) = dropped_while_away();
		let hub = if replaced { hub() } else { first };
		let mut c = Window::open(&hub, &path);
		type_known(&mut c, "theirs ");
		save(&mut c);
		a.files.in_process(LOCAL, &hub);
		a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { held: true, .. })));
		assert!(a.files.edits(a.doc) && a.heard(in_conflict), "replaced {replaced}");
		c.until(|w| w.text() == "mine base\n" && w.heard(in_conflict));
		let mut over = None;
		for w in [&mut a, &mut c] {
			w.heard.clear();
			w.files.save(w.doc, None, None);
			w.until(|w| {
				w.heard(|e| matches!(e, FileEvent::SaveFailed { .. } | FileEvent::Saved { .. }))
			});
			assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs base\n");
			over = w.heard.iter().find_map(|e| match e {
				FileEvent::SaveFailed { failure: SaveFailure::Changed(disk), .. } => Some(disk.hash),
				_ => None,
			});
			assert!(over.is_some(), "replaced {replaced}: {:?}", w.heard);
		}
		a.files.save(a.doc, None, over);
		a.until(|w| w.heard(|e| matches!(e, FileEvent::Saved { .. })));
		assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine base\n");
	}
}

/// A window of a build from before saves had numbers: its saves are answered,
/// and its revert drops the text for everyone, as it always did.
#[test]
fn a_window_of_an_older_build_is_served_as_before() {
	let (_dir, path) = fixture("f.txt", "base\n");
	let hub = hub();
	let mut a = Window::open(&hub, &path);
	let (tx, heard) = flume::unbounded();
	let sink = Sink::Values(Arc::new(move |r| {
		let _ = tx.send(r);
	}));
	let conn = hub.attach(Access::Edit, sink);
	let next = |want: fn(&Reply) -> bool| {
		loop {
			let reply = heard.recv_timeout(PATIENCE).expect("an answer");
			if want(&reply) {
				return reply;
			}
		}
	};
	hub.request(conn, Request::Open { id: 1, path: path_of(&path), create: false });
	let Reply::Meta { handle, .. } = next(|r| matches!(r, Reply::Meta { .. })) else {
		unreachable!();
	};
	next(|r| matches!(r, Reply::Chunk { last: true, .. }));
	type_known(&mut a, "one ");
	hub.request(conn, Request::Save {
		handle,
		version: 0,
		to: None,
		over: None,
		create_dirs: false,
		save: 0,
	});
	next(|r| matches!(r, Reply::Saved { save: 0, .. }));
	assert_eq!(std::fs::read_to_string(&path).unwrap(), "one base\n");
	type_known(&mut a, "two ");
	hub.request(conn, Request::Revert { handle, leaving: false });
	a.until(|w| w.text() == "one base\n");
}

/// The file was renamed, and another came to its old name, before the window
/// with the dropped text returned: the text goes to the renamed file.
#[test]
fn a_returning_text_follows_a_rename_past_a_file_of_the_old_name() {
	for shown in [true, false] {
		let (_dir, old, hub, mut a) = dropped_while_away();
		let new = old.with_file_name("new.txt");
		let mut c = Window::open(&hub, &old);
		rename(&mut c, &old, &new);
		c.until(|w| is_named(w, "new.txt"));
		if !shown {
			c.files.close(c.doc);
		}
		std::fs::write(&old, "base\n").unwrap();
		a.files.in_process(LOCAL, &hub);
		a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { held: true, .. })));
		save(&mut a);
		assert_eq!(std::fs::read_to_string(&old).unwrap(), "base\n", "shown {shown}");
		assert_eq!(std::fs::read_to_string(&new).unwrap(), "mine base\n", "shown {shown}");
	}
}

/// Renamed with the link down, and the hub replaced before it is back: the
/// text goes on at the new path, from the journal or from the window.
#[test]
fn text_renamed_while_away_finds_its_path_at_a_replaced_hub() {
	for journaled in [false, true] {
		let (dir, old) = fixture("old.txt", "base\n");
		let new = old.with_file_name("new.txt");
		let start = || if journaled { hub_in(dir.path()) } else { hub() };
		let first = start();
		let mut a = Window::open(&first, &old);
		type_known(&mut a, "mine ");
		a.files.disconnect(LOCAL);
		rename(&mut a, &old, &new);
		drop(first);
		a.loaded = false;
		a.files.in_process(LOCAL, &start());
		a.until(|w| w.loaded && w.text() == "mine base\n");
		save(&mut a);
		assert!(!old.exists(), "journaled {journaled}: the old name came back");
		assert_eq!(std::fs::read_to_string(&new).unwrap(), "mine base\n");
	}
}

/// The hub took the rename and the link went before its answer: the window
/// that made it still learns where the file is.
#[test]
fn a_rename_whose_answer_was_lost_is_followed() {
	let (_dir, old) = fixture("old.txt", "base\n");
	let new = old.with_file_name("new.txt");
	let hub = hub();
	let (mut a, mut b) = (Window::open(&hub, &old), Window::open(&hub, &old));
	type_known(&mut a, "mine ");
	rename(&mut a, &old, &new);
	b.until(|w| is_named(w, "new.txt"));
	a.files.disconnect(LOCAL);
	a.files.in_process(LOCAL, &hub);
	// The hub answers in order: the rename and the return before this.
	type_known(&mut a, "more ");
	assert!(is_named(&a, "new.txt"), "{:?}", told(&a));
	save(&mut a);
	assert!(!old.exists());
	assert_eq!(std::fs::read_to_string(&new).unwrap(), "more mine base\n");
}

/// Text reverted with the link down does not come back with the window, as
/// text or as a note, and what someone else typed since stays.
#[test]
fn text_reverted_while_away_stays_dropped() {
	let (_dir, path, hub, mut a) = dropped_while_away();
	let mut c = Window::open(&hub, &path);
	type_known(&mut c, "theirs ");
	a.files.revert(a.doc);
	a.loaded = false;
	a.files.in_process(LOCAL, &hub);
	a.until(|w| w.loaded);
	// The hub heard all the window had to say by the time it answers this.
	type_known(&mut a, "more ");
	c.until(|w| w.text().starts_with("more "));
	assert_eq!((a.text(), c.text()), ("more theirs base\n".into(), "more theirs base\n".into()));
	assert!(drafts(&a).is_empty());
}

/// A window whose text was given up without a link, and the file opened in it
/// again before it hears from the hub that the old document is back.
fn opened_again_after_a_discard() -> (tempfile::TempDir, PathBuf, Window) {
	let (dir, path) = fixture("a.txt", "text\n");
	let hub = hub();
	let mut w = Window::open(&hub, &path);
	type_known(&mut w, "unsaved ");
	w.files.disconnect(LOCAL);
	dont_save(&mut w);
	w.files.in_process(LOCAL, &hub);
	w.doc = w.files.open(&FileRef::local(&path), true);
	(w.rope, w.loaded) = (Rope::new(), false);
	w.heard.clear();
	// A slow link: the hub is done with all it was sent before the window
	// hears of any of it.
	thread::sleep(Duration::from_millis(300));
	(dir, path, w)
}

/// Text given up without a link: the document opened again before that is
/// settled stays open at the hub.
#[test]
fn a_file_opened_again_outlives_the_text_given_up_before() {
	let (_dir, path, mut w) = opened_again_after_a_discard();
	w.until(|w| w.loaded);
	w.type_at(0, "typed ");
	save(&mut w);
	assert_eq!(std::fs::read_to_string(&path).unwrap(), "typed text\n");
}

/// As above, typing once the text given up is gone from the new one.
#[test]
fn a_file_opened_again_loses_the_text_given_up_before_it_is_typed_in() {
	let (_dir, path, mut w) = opened_again_after_a_discard();
	w.until(|w| w.loaded && w.text() == "text\n");
	w.type_at(0, "typed ");
	save(&mut w);
	assert_eq!(std::fs::read_to_string(&path).unwrap(), "typed text\n");
}

/// Don't Save with the link down, a rename, and a hub that has the text from
/// its journal: the text is gone all the same.
#[test]
fn text_discarded_while_away_is_not_restored_from_a_journal() {
	for renames in [false, true] {
		let (dir, old) = fixture("old.txt", "base\n");
		let new = old.with_file_name("new.txt");
		let first = hub_in(dir.path());
		let mut a = Window::open(&first, &old);
		type_known(&mut a, "mine ");
		a.files.disconnect(LOCAL);
		dont_save(&mut a);
		if renames {
			rename(&mut a, &old, &new);
		}
		drop(first);
		assert_eq!(journals(dir.path()), 1);
		let second = hub_in(dir.path());
		a.files.in_process(LOCAL, &second);
		let start = Instant::now();
		while journals(dir.path()) > 0 {
			// No block shows the file any more: only the link goes on.
			a.files.poll().for_each(drop);
			assert!(start.elapsed() < PATIENCE, "renames {renames}: the text is still kept");
			thread::sleep(Duration::from_millis(2));
		}
		let path = if renames { &new } else { &old };
		assert_eq!(Window::open(&second, path).text(), "base\n", "renames {renames}");
	}
}

/// Renamed by the window with the dropped text while it was away, another file
/// at the old name by its return: the text goes to the renamed file, which
/// someone may have written since, or another window renamed on.
#[test]
fn a_returning_text_follows_its_windows_own_rename() {
	for (written, renamed_on) in [(false, false), (true, false), (false, true), (true, true)] {
		let when = format!("written {written}, renamed on {renamed_on}");
		let (_dir, old, hub, mut a) = dropped_while_away();
		let mut new = old.with_file_name("new.txt");
		// Told first, the hub has let go of the buffer by now.
		let mut other = Window::open(&hub, Path::new("note:0a1b2c"));
		rename(&mut a, &old, &new);
		if renamed_on {
			let on = old.with_file_name("on.txt");
			rename(&mut other, &new, &on);
			new = on;
		}
		std::fs::write(&old, "another\n").unwrap();
		if written {
			std::fs::write(&new, "base\nmore\n").unwrap();
		}
		a.files.in_process(LOCAL, &hub);
		a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { held: true, .. })));
		assert_eq!(a.text(), "mine base\n", "{when}");
		assert_eq!(Window::open(&hub, &old).text(), "another\n", "{when}");
		assert_eq!(Window::open(&hub, &new).text(), "mine base\n", "{when}");
	}
}

/// The rename's answer is lost with the link and the window asks again: the
/// text still finds the renamed file.
#[test]
fn a_returning_text_follows_a_rename_told_twice() {
	let (_dir, old, hub, mut a) = dropped_while_away();
	let new = old.with_file_name("new.txt");
	rename(&mut a, &old, &new);
	std::fs::write(&old, "another\n").unwrap();
	a.files.in_process(LOCAL, &hub);
	thread::sleep(Duration::from_millis(50));
	a.files.disconnect(LOCAL);
	a.files.in_process(LOCAL, &hub);
	a.until(|w| w.heard(|e| matches!(e, FileEvent::Returned { held: true, .. })));
	save(&mut a);
	assert_eq!(std::fs::read_to_string(&old).unwrap(), "another\n");
	assert_eq!(std::fs::read_to_string(&new).unwrap(), "mine base\n");
}

/// The buffer still open, its file renamed by a window that is away and then
/// on by another: it is found where it is, whatever has the old name.
#[cfg(unix)]
#[test]
fn an_open_buffer_follows_a_rename_told_after_the_next() {
	let (_dir, old) = fixture("old.txt", "base\n");
	let (new, on) = (old.with_file_name("new.txt"), old.with_file_name("on.txt"));
	let hub = hub();
	let mut a = Window::open(&hub, &old);
	let mut other = Window::open(&hub, Path::new("note:0a1b2c"));
	type_known(&mut a, "mine ");
	a.files.disconnect(LOCAL);
	rename(&mut a, &old, &new);
	rename(&mut other, &new, &on);
	std::fs::write(&old, "another\n").unwrap();
	a.files.in_process(LOCAL, &hub);
	a.until(|w| is_named(w, "on.txt"));
	save(&mut a);
	assert_eq!(std::fs::read_to_string(&old).unwrap(), "another\n");
	assert_eq!(std::fs::read_to_string(&on).unwrap(), "mine base\n");
	assert!(!new.exists());
}

/// The buffer still open, its file renamed by a window that is away and then
/// written by another program: the text goes on at the renamed file, in
/// conflict, whatever has the old name and wherever that was renamed next.
#[test]
fn an_open_buffer_follows_its_windows_rename_to_a_file_written_since() {
	// The last: the hub took the file of the old name for a touched one.
	let cases = [
		(None, false, false),
		(Some("another\n"), false, false),
		(None, true, false),
		(Some("base\n"), false, true),
	];
	for (at_old, renamed_on, seen) in cases {
		let when = format!("old name {at_old:?}, renamed on {renamed_on}, seen {seen}");
		let (_dir, old) = fixture("old.txt", "base\n");
		let mut new = old.with_file_name("new.txt");
		let hub = hub();
		let mut a = Window::open(&hub, &old);
		let mut other = Window::open(&hub, Path::new("note:0a1b2c"));
		type_known(&mut a, "mine ");
		a.files.disconnect(LOCAL);
		rename(&mut a, &old, &new);
		if renamed_on {
			let on = old.with_file_name("on.txt");
			rename(&mut other, &new, &on);
			new = on;
		}
		if let Some(text) = at_old {
			std::fs::write(&old, text).unwrap();
		}
		std::fs::write(&new, "base\nmore\n").unwrap();
		if seen {
			thread::sleep(WATCH_SETTLE * 2);
		}
		a.files.in_process(LOCAL, &hub);
		a.files.save(a.doc, None, None);
		let name = new.file_name().and_then(|name| name.to_str()).unwrap();
		let refused = |e: &FileEvent| matches!(e, FileEvent::SaveFailed { .. });
		let written = |e: &FileEvent| matches!(e, FileEvent::Saved { .. });
		a.until(|w| w.heard(refused) || w.heard(written));
		assert!(!a.heard(written), "{when}: saved without a question");
		a.until(|w| is_named(w, name) && w.heard(in_conflict));
		assert_eq!(a.text(), "mine base\n", "{when}");
		assert_eq!(std::fs::read_to_string(&old).ok().as_deref(), at_old, "{when}");
		assert_eq!(std::fs::read_to_string(&new).unwrap(), "base\nmore\n", "{when}");
	}
}

/// The rename undone by another program before the window returned, in a file
/// that was written while open before: the text stays with it.
#[test]
fn an_open_buffer_stays_when_its_windows_rename_was_undone() {
	let (_dir, old) = fixture("old.txt", "base\n");
	let new = old.with_file_name("new.txt");
	let hub = hub();
	let mut a = Window::open(&hub, &old);
	std::fs::write(&old, "written\n").unwrap();
	a.until(|w| w.text() == "written\n");
	type_known(&mut a, "mine ");
	a.files.disconnect(LOCAL);
	rename(&mut a, &old, &new);
	std::fs::rename(&new, &old).unwrap();
	a.files.in_process(LOCAL, &hub);
	save(&mut a);
	assert_eq!(std::fs::read_to_string(&old).unwrap(), "mine written\n");
	assert!(!new.exists());
}

/// A window's text saved while it was away, and someone else's typed since:
/// back, it has no edits of its own to write.
#[test]
fn a_window_back_after_its_text_was_saved_has_no_edits() {
	let (_dir, path) = fixture("g.txt", "base\n");
	let hub = hub();
	let (mut a, mut b) = (Window::open(&hub, &path), Window::open(&hub, &path));
	type_known(&mut a, "mine ");
	b.until(|w| w.text() == "mine base\n");
	a.files.disconnect(LOCAL);
	save(&mut b);
	type_known(&mut b, "theirs ");
	assert!(a.files.edits(a.doc), "not known to be saved");
	a.files.in_process(LOCAL, &hub);
	a.until(|w| w.text() == "theirs mine base\n" && !w.files.edits(w.doc));
	assert!(a.files.dirty(a.doc));
}

/// `path` as a request says it.
fn path_of(path: &Path) -> String {
	path.to_string_lossy().into_owned()
}
