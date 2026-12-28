//! Looking for a file a link names that is not there ([`Request::Locate`]):
//! files with its name in the project's checkouts
//! ([`stencil_files::locate`]) and what git says became of it
//! ([`stencil_git::fate`]).
//!
//! [`Request::Locate`]: super::wire::Request::Locate

use std::{
	path::{Path, PathBuf},
	sync::atomic::AtomicBool,
	time::{Duration, Instant},
};

use stencil_files::{locate, proto::path_string, search::project_root};

use super::{
	hub::below,
	wire::{self, Located},
};

/// How long the checkouts are searched.
const SEARCH_FOR: Duration = Duration::from_secs(5);

/// Where the file a link followed from folder `dir` names may be, when it is
/// not at `path`; `written` is the path as the link writes it.
///
/// Looks in the project holding `dir`, its other worktrees, then the
/// repository `path` itself is in, if another (a folder outside any is not
/// walked: it may be the whole disk). A file git saw move leads, whatever its
/// name is now; before it one that `renames`, made in Tern (from, to; oldest
/// first), moved.
pub fn find(
	dir: &Path,
	path: &Path,
	written: &str,
	renames: &[(PathBuf, PathBuf)],
	stop: &AtomicBool,
) -> Located {
	let mut roots = vec![project_root(existing(dir))];
	let renamed = renamed(&roots[0], path, written, renames);
	let mut capped = false;
	#[cfg(desktop)]
	let fate = history::ask(&mut roots, path, written, stop, &mut capped);
	let name = if written.is_empty() {
		path_string(path)
	} else {
		written.to_owned()
	};
	// A plain folder, as the home folder, can use up the whole look: last.
	roots.sort_by_key(|root| !matches!(stencil_vcs::detect(root), Ok(Some(_))));
	let (near, part) = locate::by_name(&roots, &name, stop, Instant::now() + SEARCH_FOR);
	capped |= part;
	#[cfg(desktop)]
	let (near, deleted) = history::apply(fate, near, &roots, stop, &mut capped);
	#[cfg(not(desktop))]
	let deleted = None;
	let mut near: Vec<wire::Near> = near
		.into_iter()
		.map(|n| wire::Near { path: path_string(&n.path), root: path_string(&n.root) })
		.collect();
	if let Some(to) = &renamed {
		let (path, root) = spelled(&roots, to).unwrap_or_else(|| (to.clone(), project_root(to)));
		near.retain(|n| !same(Path::new(&n.path), to));
		near.insert(0, wire::Near { path: path_string(&path), root: path_string(&root) });
	}
	Located {
		root: roots
			.first()
			.map_or_else(String::new, |root| path_string(root)),
		near,
		deleted: deleted.filter(|_| renamed.is_none()),
		capped,
	}
}

/// The file `to`, its folders' symlinks resolved, spelled below the checkout
/// of `roots` that holds it, as what is found there is, and that checkout.
fn spelled(roots: &[PathBuf], to: &Path) -> Option<(PathBuf, PathBuf)> {
	roots
		.iter()
		.filter_map(|root| Some((to.strip_prefix(real(root)).ok()?, root)))
		.min_by_key(|(rel, _)| rel.components().count())
		.map(|(rel, root)| (root.join(rel), root.clone()))
}

/// Where `renames`, their folders' symlinks resolved, put the file at `path`,
/// or at `written` below `root`, if it is still there.
fn renamed(
	root: &Path,
	path: &Path,
	written: &str,
	renames: &[(PathBuf, PathBuf)],
) -> Option<PathBuf> {
	// An absolute `written` replaces `root`.
	[real(path), real(&root.join(written))]
		.into_iter()
		.find_map(|was| {
			let now = renames
				.iter()
				.fold(was.clone(), |at, (from, to)| below(&at, from, to).unwrap_or(at));
			(now != was && now.is_file()).then_some(now)
		})
}

/// `dir`, or the nearest folder above it that is still there.
fn existing(dir: &Path) -> &Path {
	if dir.is_dir() {
		dir
	} else {
		locate::nearest_dir(dir).unwrap_or(dir)
	}
}

/// `path` with the symlinks of its nearest folder still there resolved.
fn real(path: &Path) -> PathBuf {
	let base = existing(path);
	let rest = path.strip_prefix(base).unwrap_or_else(|_| Path::new(""));
	dunce::canonicalize(base).map_or_else(|_| path.to_path_buf(), |base| base.join(rest))
}

/// Whether `a` and `b` are the same place, symlinks followed.
fn same(a: &Path, b: &Path) -> bool {
	a == b || matches!((dunce::canonicalize(a), dunce::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// What git tells of the missing file; phones run no git.
#[cfg(desktop)]
mod history {
	use std::{
		path::{Path, PathBuf},
		sync::atomic::AtomicBool,
		time::{Duration, Instant},
	};

	use stencil_files::{
		locate::{self, Near},
		proto::path_string,
		search::project_root,
	};
	use stencil_git::{
		GitConfig, Repo,
		fate::{self, Fate},
		read,
	};

	use super::{super::wire::LastVersion, real, same, spelled};

	/// How long git is asked what became of the file.
	const GIT_FOR: Duration = Duration::from_secs(3);
	/// How long the files found are compared with the one deleted.
	const COMPARE_FOR: Duration = Duration::from_secs(2);

	/// What became of the file at `path`, written as `written`, and the
	/// repository that says so. Adds the other worktrees of the project
	/// `roots` holds, and `path`'s own repository, to `roots`. Sets `capped`
	/// when git had no time to tell all.
	pub(super) fn ask(
		roots: &mut Vec<PathBuf>,
		path: &Path,
		written: &str,
		stop: &AtomicBool,
		capped: &mut bool,
	) -> Option<(Repo, Fate)> {
		let mut told = None;
		let other = locate::nearest_dir(path).map(project_root);
		let until = Instant::now() + GIT_FOR;
		for root in roots.first().cloned().into_iter().chain(other) {
			let Ok(repo) = Repo::open(&root, GitConfig::default()) else {
				continue;
			};
			for checkout in std::iter::once(root).chain(read::checkouts(&repo).unwrap_or_default()) {
				if !roots.iter().any(|r| same(r, &checkout)) {
					roots.push(checkout);
				}
			}
			if told.is_some() {
				continue;
			}
			let fate = names(&repo.root, path, written)
				.into_iter()
				// The link may start at another folder than the file it names.
				.filter(|rel| repo.root.join(rel).symlink_metadata().is_err())
				.find_map(|rel| {
					let (fate, cut) = fate::of(&repo, &rel, stop, until);
					*capped |= cut;
					fate
				});
			told = fate.map(|fate| (repo, fate));
		}
		told
	}

	/// Puts where the file moved first in `near`, the files with its name;
	/// else tells its last version. A move git was not told of (a plain `mv`)
	/// is seen by the file's text; sets `capped` when there was no time to
	/// compare all.
	pub(super) fn apply(
		told: Option<(Repo, Fate)>,
		mut near: Vec<Near>,
		roots: &[PathBuf],
		stop: &AtomicBool,
		capped: &mut bool,
	) -> (Vec<Near>, Option<LastVersion>) {
		match told {
			None => (near, None),
			Some((repo, Fate::Moved(to))) => {
				let to = repo.root.join(to);
				let (path, root) = spelled(roots, &to).unwrap_or((to, repo.root));
				let moved = Near { path, root };
				near.retain(|n| !same(&n.path, &moved.path));
				near.insert(0, moved);
				(near, None)
			},
			Some((repo, Fate::Deleted { path, rev })) => {
				// Another worktree's file is its own, not this one moved.
				let here: Vec<(usize, String)> = near
					.iter()
					.enumerate()
					.filter(|(_, n)| same(&n.root, &repo.root))
					.filter_map(|(at, n)| {
						let rel = n.path.strip_prefix(&n.root).ok()?.to_str()?;
						Some((at, rel.replace('\\', "/")))
					})
					.collect();
				let rels: Vec<&str> = here.iter().map(|(_, rel)| rel.as_str()).collect();
				let until = Instant::now() + COMPARE_FOR;
				let (at, cut) = fate::moved_unstaged(&repo, &path, &rev, &rels, stop, until);
				*capped |= cut;
				if let Some(i) = at {
					near[..=here[i].0].rotate_right(1);
					return (near, None);
				}
				(near, Some(LastVersion { root: path_string(&repo.root), path, rev }))
			},
		}
	}

	/// What the file may be called from the repository at `root`: `path` below
	/// it, and `written`, which agents often start at the project's root.
	fn names(root: &Path, path: &Path, written: &str) -> Vec<String> {
		let below = real(path)
			.strip_prefix(real(root))
			.ok()
			.and_then(|rel| rel.to_str())
			.map(|rel| rel.replace('\\', "/"));
		let own = written
			.strip_prefix("./")
			.unwrap_or(written)
			.replace('\\', "/");
		let plain = !own.is_empty()
			&& !own.starts_with(['/', '~'])
			&& !own.split('/').any(|part| part == "..");
		let mut names: Vec<String> = below.into_iter().filter(|rel| !rel.is_empty()).collect();
		if plain && !names.contains(&own) {
			names.push(own);
		}
		names
	}
}

#[cfg(all(test, desktop))]
mod tests {
	use std::{fs, path::PathBuf, process::Command};

	use super::*;

	fn git(dir: &Path, args: &[&str]) {
		let out = Command::new("git")
			.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
			.args(args)
			.current_dir(dir)
			.output()
			.expect("git runs");
		assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
	}

	fn put(root: &Path, file: &str) {
		let path = root.join(file);
		fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
		fs::write(path, format!("{file}\n").repeat(9)).expect("a file");
	}

	/// `shop` with `files` committed, in a folder of its own.
	fn shop(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
		let dir = tempfile::tempdir().expect("a folder");
		let root = dunce::canonicalize(dir.path())
			.expect("a folder")
			.join("shop");
		fs::create_dir(&root).expect("a folder");
		git(&root, &["init", "-q"]);
		for file in files {
			put(&root, file);
		}
		git(&root, &["add", "-A"]);
		git(&root, &["commit", "-qm", "one"]);
		(dir, root)
	}

	fn look(dir: &Path, written: &str) -> Located {
		find(dir, &dir.join(written), written, &[], &AtomicBool::new(false))
	}

	fn paths(found: &Located) -> Vec<PathBuf> {
		found.near.iter().map(|n| PathBuf::from(&n.path)).collect()
	}

	#[test]
	fn one_several_and_no_match_are_told_best_first() {
		let (_dir, root) = shop(&["src/cart/total.rs", "old/total.rs", "docs/a.md"]);
		assert_eq!(paths(&look(&root, "cart/total.rs")), [
			root.join("src/cart/total.rs"),
			root.join("old/total.rs")
		]);
		let elsewhere = look(&root.join("src"), "docs/a.md");
		assert_eq!(paths(&elsewhere), [root.join("docs/a.md")]);
		assert_eq!(elsewhere.deleted, None, "it is still there");
		let none = look(&root, "src/none.rs");
		assert_eq!((none.near, none.deleted, none.capped), (Vec::new(), None, false));
	}

	#[test]
	fn a_file_only_another_worktree_has_is_found_there() {
		let (_dir, root) = shop(&["a.rs"]);
		let other = root.with_file_name("shop-pay");
		git(&root, &["worktree", "add", "-q", "-b", "pay", other.to_str().expect("UTF-8")]);
		put(&other, "src/pay.rs");
		let found = look(&root, "src/pay.rs");
		assert_eq!(paths(&found), [other.join("src/pay.rs")]);
		assert_eq!(Path::new(&found.near[0].root), other);
	}

	#[test]
	fn git_tells_a_deleted_file_from_a_moved_one() {
		let (_dir, root) = shop(&["src/gone.rs", "src/old.rs"]);
		git(&root, &["rm", "-q", "src/gone.rs"]);
		git(&root, &["mv", "src/old.rs", "new.rs"]);
		git(&root, &["commit", "-qm", "two"]);
		let gone = look(&root, "src/gone.rs");
		assert!(gone.near.is_empty());
		assert_eq!(gone.deleted.map(|d| d.path).as_deref(), Some("src/gone.rs"));
		let moved = look(&root, "src/old.rs");
		assert_eq!((paths(&moved), moved.deleted), (vec![root.join("new.rs")], None));
		// Written from the project's root in a chat working in a folder of it.
		fs::create_dir(root.join("docs")).expect("a folder");
		assert!(look(&root.join("docs"), "src/gone.rs").deleted.is_some());
	}

	#[test]
	fn a_file_moved_without_telling_git_leads_in_place_of_its_last_version() {
		let (_dir, root) = shop(&["src/gone.rs", "lib/src/gone.rs"]);
		fs::create_dir(root.join("new")).expect("a folder");
		fs::rename(root.join("src/gone.rs"), root.join("new/gone.rs")).expect("a move");
		let found = look(&root, "src/gone.rs");
		assert_eq!(paths(&found), [root.join("new/gone.rs"), root.join("lib/src/gone.rs")]);
		assert_eq!(found.deleted, None);
	}

	#[cfg(unix)]
	#[test]
	fn a_look_git_had_no_time_to_answer_says_it_is_partial() {
		let (_dir, root) = shop(&["src/gone.rs", "a.rs"]);
		git(&root, &["rm", "-q", "src/gone.rs"]);
		git(&root, &["commit", "-qm", "two"]);
		// A history that takes too long: `git log` waits for the other end.
		let pipe = root.join(".git/mailmap");
		let made = Command::new("mkfifo").arg(&pipe).status();
		assert!(made.expect("mkfifo runs").success());
		git(&root, &["config", "mailmap.file", pipe.to_str().expect("UTF-8")]);
		let found = look(&root, "src/gone.rs");
		assert_eq!((found.near, found.deleted, found.capped), (Vec::new(), None, true));
	}

	/// The hub keeps renames with their folders' symlinks resolved.
	#[cfg(unix)]
	#[test]
	fn a_file_renamed_in_tern_leads_in_a_chat_that_works_through_a_symlink() {
		let (_dir, root) = shop(&["old.txt"]);
		let link = root.with_file_name("link");
		std::os::unix::fs::symlink(&root, &link).expect("a symlink");
		fs::create_dir(root.join("docs")).expect("a folder");
		// Renamed, then moved keeping its name, which the search finds too.
		for to in ["new.txt", "docs/old.txt"] {
			let renames = [(root.join("old.txt"), root.join(to))];
			fs::rename(&renames[0].0, &renames[0].1).expect("a rename");
			// Git tells of it as well once it is staged.
			for staged in [false, true] {
				if staged {
					git(&root, &["add", "-A"]);
				}
				let stop = AtomicBool::new(false);
				let found = find(&link, &link.join("old.txt"), "old.txt", &renames, &stop);
				assert_eq!(paths(&found), [link.join(to)], "{to}, staged: {staged}");
				assert_eq!(found.near[0].root, found.root);
				assert_eq!(found.deleted, None);
			}
			git(&root, &["reset", "-q", "--hard"]);
		}
	}

	/// Git names files from its root with the symlinks resolved.
	#[cfg(unix)]
	#[test]
	fn a_file_moved_in_git_is_in_the_checkout_of_a_chat_that_works_through_a_symlink() {
		let (_dir, root) = shop(&["src/old.rs"]);
		let link = root.with_file_name("link");
		std::os::unix::fs::symlink(&root, &link).expect("a symlink");
		git(&root, &["mv", "src/old.rs", "src/new.rs"]);
		git(&root, &["commit", "-qm", "two"]);
		let found = look(&link, "src/old.rs");
		assert_eq!(paths(&found), [link.join("src/new.rs")]);
		assert_eq!(found.near[0].root, found.root);
	}

	#[test]
	fn the_same_file_in_another_worktree_is_no_move() {
		// Beside the checkout, and inside it.
		for at in ["../other", ".claude/worktrees/other"] {
			let (_dir, root) = shop(&["src/gone.rs"]);
			git(&root, &["worktree", "add", "-q", "--detach", at]);
			let other = dunce::canonicalize(root.join(at)).expect("the worktree");
			fs::remove_file(root.join("src/gone.rs")).expect("the file");
			let found = look(&root, "src/gone.rs");
			assert_eq!(paths(&found), [other.join("src/gone.rs")], "{at}");
			assert_eq!(Path::new(&found.near[0].root), other);
			assert!(found.deleted.is_some(), "{at}");
		}
	}

	#[test]
	fn a_link_from_a_plain_folder_is_looked_for_in_its_own_project_first() {
		let (_a, root) = shop(&["new/b.rs"]);
		let plain = tempfile::tempdir().expect("a folder");
		put(plain.path(), "b.rs");
		let found = find(plain.path(), &root.join("b.rs"), "b.rs", &[], &AtomicBool::new(false));
		assert_eq!(paths(&found).first(), Some(&root.join("new/b.rs")));
		assert_eq!(found.root, path_string(&root));
	}

	#[test]
	fn a_link_out_of_the_chats_project_is_looked_for_in_its_own() {
		let (_a, here) = shop(&["a.rs"]);
		let (_b, there) = shop(&["src/b.rs"]);
		let path = there.join("lib/b.rs");
		let text = path.to_str().expect("UTF-8");
		let found = find(&here, &path, text, &[], &AtomicBool::new(false));
		assert_eq!(paths(&found), [there.join("src/b.rs")]);
	}
}
