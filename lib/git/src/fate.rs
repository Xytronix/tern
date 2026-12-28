//! What became of a file that is not on disk any more: moved, or deleted, and
//! where its last version is.

use std::{cell::Cell, sync::atomic::AtomicBool, time::Instant};

use crate::{Repo, model::Oid, run::Answer};

/// The most moves in a row [`of`] follows.
const HOPS: usize = 8;

/// What became of a file ([`of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
	/// It is at this path of the worktree now.
	Moved(String),
	/// It was deleted: `path` at commit `rev` is its last version.
	Deleted {
		/// The path it had last.
		path: String,
		/// The last commit that holds it.
		rev:  Oid,
	},
}

/// Git asked about a repository until a deadline or a cancel.
struct Ask<'a> {
	repo:   &'a Repo,
	cancel: &'a AtomicBool,
	until:  Instant,
	/// That ended git before it answered.
	cut:    Cell<bool>,
}

impl<'a> Ask<'a> {
	const fn new(repo: &'a Repo, cancel: &'a AtomicBool, until: Instant) -> Self {
		Self { repo, cancel, until, cut: Cell::new(false) }
	}

	/// What `git args` answered.
	fn answer(&self, args: &[&str]) -> Option<Answer> {
		let answer = self.repo.git_until(args, self.cancel, self.until);
		if answer.is_none() {
			self.cut.set(true);
		}
		answer
	}

	/// The output of `git args`, unless it failed.
	fn git(&self, args: &[&str]) -> Option<Vec<u8>> {
		self.answer(args)?.ok()
	}
}

/// What became of `path`, which is not on disk, and whether `until` or
/// `cancel` ended the look before git had told all.
///
/// `path` is from `repo`'s root, `/`-separated. `None` when `HEAD`'s history
/// never held it, it was a folder, or git was ended before it told anything.
///
/// A file `HEAD` still holds was deleted (or moved, once staged) without a
/// commit. A delete a merge commit alone made is not seen. Where a moved file
/// cannot be followed further, its version before that move is the last known.
/// Another file that took its new path since is not taken for it.
pub fn of(repo: &Repo, path: &str, cancel: &AtomicBool, until: Instant) -> (Option<Fate>, bool) {
	let ask = Ask::new(repo, cancel, until);
	let mut last = None;
	let fate = follow(&ask, path, &mut last).or(last);
	(fate, ask.cut.get())
}

/// Follows `path` for [`of`] to where it is or its last version is; `None`
/// where it cannot be followed further than to `last`, the version before the
/// last move followed.
fn follow(ask: &Ask<'_>, path: &str, last: &mut Option<Fate>) -> Option<Fate> {
	let repo = ask.repo;
	let git = |args: &[&str]| ask.git(args);
	// Whether `<rev>:<path>` is a file.
	let is_file = |rev: &str, path: &str| {
		git(&["cat-file", "-t", &format!("{rev}:{path}")])
			.is_some_and(|kind| line(&kind) == Some("blob"))
	};
	// The first commit after `since` that added (`A`) or deleted (`D`) `path`,
	// and its parent; the last of all without `since`.
	let change = |filter: &str, since: Option<&str>, path: &str| {
		let filter = format!("--diff-filter={filter}");
		let range = since.map_or_else(|| String::from("HEAD"), |since| format!("{since}..HEAD"));
		let mut args = vec![
			"--literal-pathspecs",
			"log",
			"--no-show-signature",
			// Else a merge hides a branch that both added and deleted it.
			"--full-history",
			"--no-renames",
			&filter,
			"--format=%H %P",
		];
		args.extend(match since {
			Some(_) => &["--ancestry-path", "--topo-order"][..],
			None => &["-1"],
		});
		args.extend([&range, "--", path]);
		let log = String::from_utf8(git(&args)?).ok()?;
		Some(log.lines().next_back().and_then(|ids| {
			let mut ids = ids.split(' ').map(str::to_owned);
			Some((ids.next()?, ids.next()?))
		}))
	};
	let mut path = path.to_owned();
	// The commit that put the file at `path`, once it was followed there.
	let mut since: Option<String> = None;
	for _ in 0..HOPS {
		let held = is_file("HEAD", &path);
		// Added after the file came to `path`: maybe another one of that name.
		let again = if held && since.is_some() {
			change("A", since.as_deref(), &path)?
		} else {
			None
		};
		if held && again.is_none() {
			if since.is_some() && repo.root.join(&path).is_file() {
				return Some(Fate::Moved(path));
			}
			let head = git(&["rev-parse", "HEAD"])?;
			let staged = git(&[
				"diff-index",
				"--cached",
				"-M",
				"--diff-filter=R",
				"--name-status",
				"-z",
				"HEAD",
			]);
			let to = staged
				.and_then(|moves| moved_to(&moves, &path))
				.filter(|to| repo.root.join(to).is_file());
			let rev = line(&head)?.to_owned();
			return Some(to.map_or(Fate::Deleted { path, rev }, Fate::Moved));
		}
		let (commit, rev) = change("D", since.as_deref(), &path)??;
		// The log of a folder is that of the files below it.
		if !is_file(&rev, &path) {
			return None;
		}
		if let Some((back, _)) = again {
			let texts = git(&["rev-parse", &format!("{rev}:{path}"), &format!("{back}:{path}")])?;
			let mut texts = texts.split(|&b| b == b'\n');
			if texts.next() == texts.next() {
				// The delete was undone.
				since = Some(back);
				continue;
			}
		}
		let moves = git(&[
			"diff-tree",
			"-r",
			"-M",
			"--diff-filter=R",
			"--name-status",
			"--no-commit-id",
			"-z",
			&commit,
		]);
		let to = moves.and_then(|moves| moved_to(&moves, &path));
		*last = Some(Fate::Deleted { path, rev });
		path = to?;
		since = Some(commit);
	}
	None
}

/// Which of the files `found` is `path`, moved without telling git, and
/// whether `until` or `cancel` ended the look before all were compared.
///
/// It is the first with the text commit `rev` holds at `path` that `rev` does
/// not hold itself, as a copy or another empty file would be. A file git
/// cannot read is passed over. Paths are from `repo`'s root, `/`-separated.
pub fn moved_unstaged(
	repo: &Repo,
	path: &str,
	rev: &str,
	found: &[&str],
	cancel: &AtomicBool,
	until: Instant,
) -> (Option<usize>, bool) {
	let ask = Ask::new(repo, cancel, until);
	(same_text(&ask, path, rev, found), ask.cut.get())
}

fn same_text(ask: &Ask<'_>, path: &str, rev: &str, found: &[&str]) -> Option<usize> {
	if found.is_empty() {
		return None;
	}
	let mut list = vec!["ls-tree", "--name-only", "-z", rev, "--"];
	list.extend(found);
	let held = ask.git(&list)?;
	let new: Vec<usize> = (0..found.len())
		.filter(|&i| {
			!held
				.split(|&b| b == 0)
				.any(|name| name == found[i].as_bytes())
		})
		.collect();
	if new.is_empty() {
		return None;
	}
	let blob = ask.git(&["rev-parse", &format!("{rev}:{path}")])?;
	let blob = line(&blob)?;
	let mut rest = &new[..];
	while !rest.is_empty() {
		let mut args = vec!["hash-object", "--"];
		args.extend(rest.iter().map(|&i| found[i]));
		let hashes = ask.answer(&args)?.stdout;
		let hashes: Vec<&str> = std::str::from_utf8(&hashes).ok()?.lines().collect();
		if let Some(at) = hashes.iter().position(|hash| *hash == blob) {
			return rest.get(at).copied();
		}
		// Git tells each hash as it goes and ends at a file it cannot read.
		rest = rest.get(hashes.len() + 1..)?;
	}
	None
}

/// The first line of `out`, unless empty.
fn line(out: &[u8]) -> Option<&str> {
	let line = std::str::from_utf8(out).ok()?.lines().next()?.trim();
	(!line.is_empty()).then_some(line)
}

/// Where a `--name-status -z` list of renames says `path` went.
fn moved_to(moves: &[u8], path: &str) -> Option<String> {
	let mut fields = moves.split(|&b| b == 0);
	while let (Some(_), Some(from), Some(to)) = (fields.next(), fields.next(), fields.next()) {
		if from == path.as_bytes() {
			return String::from_utf8(to.to_vec()).ok();
		}
	}
	None
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		path::{Path, PathBuf},
		process::Command,
		time::Duration,
	};

	use super::*;
	use crate::GitConfig;

	/// A folder of the temp dir, removed on drop.
	struct Scratch(PathBuf);

	impl Scratch {
		fn path(&self) -> &Path {
			&self.0
		}
	}

	impl Drop for Scratch {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	fn git(dir: &Path, args: &[&str]) {
		let out = Command::new("git")
			.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
			.args(args)
			.current_dir(dir)
			.output()
			.expect("git runs");
		assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
	}

	/// A repository whose first commit holds `a/kept.rs`, `a/gone.rs` and
	/// `a/old.rs`, each with its own text.
	fn repo(name: &str) -> (Scratch, Repo) {
		let dir = std::env::temp_dir().join(format!("git-fate-{name}-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).expect("a folder");
		let dir = Scratch(dir);
		git(dir.path(), &["init", "-q"]);
		fs::create_dir(dir.path().join("a")).expect("a folder");
		for name in ["kept", "gone", "old"] {
			fs::write(dir.path().join(format!("a/{name}.rs")), format!("{name}\n").repeat(9))
				.expect("a file");
		}
		git(dir.path(), &["add", "-A"]);
		git(dir.path(), &["commit", "-qm", "one"]);
		let repo = Repo::open(dir.path(), GitConfig::default()).expect("a repository");
		(dir, repo)
	}

	fn fate(repo: &Repo, path: &str) -> Option<Fate> {
		let until = Instant::now() + Duration::from_secs(30);
		let (fate, cut) = of(repo, path, &AtomicBool::new(false), until);
		assert!(!cut, "git had the time");
		fate
	}

	fn head(repo: &Repo) -> String {
		repo
			.git(&["rev-parse", "HEAD"])
			.expect("a commit")
			.trim()
			.to_owned()
	}

	#[test]
	fn a_deleted_files_last_version_is_the_commit_before_the_delete() {
		let (dir, repo) = repo("deleted");
		let held = head(&repo);
		git(dir.path(), &["rm", "-q", "a/gone.rs"]);
		let deleted = Some(Fate::Deleted { path: String::from("a/gone.rs"), rev: held });
		assert_eq!(fate(&repo, "a/gone.rs"), deleted, "deleted, not committed");
		git(dir.path(), &["commit", "-qm", "two"]);
		git(dir.path(), &["commit", "-q", "--allow-empty", "-m", "three"]);
		assert_eq!(fate(&repo, "a/gone.rs"), deleted);
		assert_eq!(fate(&repo, "a/never.rs"), None);
	}

	#[test]
	fn a_moved_file_is_followed_to_where_it_is_or_was_last() {
		let (dir, repo) = repo("moved");
		git(dir.path(), &["mv", "a/old.rs", "a/mid.rs"]);
		assert_eq!(fate(&repo, "a/old.rs"), Some(Fate::Moved("a/mid.rs".into())), "staged");
		git(dir.path(), &["commit", "-qm", "two"]);
		git(dir.path(), &["mv", "a/mid.rs", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "three"]);
		assert_eq!(fate(&repo, "a/old.rs"), Some(Fate::Moved("new.rs".into())));
		let held = head(&repo);
		git(dir.path(), &["rm", "-q", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "four"]);
		assert_eq!(
			fate(&repo, "a/old.rs"),
			Some(Fate::Deleted { path: String::from("new.rs"), rev: held })
		);
	}

	#[test]
	fn a_staged_move_whose_new_file_is_gone_leaves_the_version_in_head() {
		let (dir, repo) = repo("staged");
		// Another file had the new name once.
		git(dir.path(), &["rm", "-q", "a/gone.rs"]);
		git(dir.path(), &["commit", "-qm", "two"]);
		let deleted = Some(Fate::Deleted { path: String::from("a/old.rs"), rev: head(&repo) });
		for to in ["new.rs", "a/gone.rs"] {
			git(dir.path(), &["mv", "a/old.rs", to]);
			fs::remove_file(dir.path().join(to)).expect("the file");
			assert_eq!(fate(&repo, "a/old.rs"), deleted, "{to}");
			git(dir.path(), &["reset", "-q", "--hard"]);
		}
	}

	#[test]
	fn a_moved_file_a_merge_dropped_leaves_the_version_before_the_move() {
		let (dir, repo) = repo("dropped");
		let held = head(&repo);
		git(dir.path(), &["branch", "-m", "main"]);
		git(dir.path(), &["checkout", "-qb", "side"]);
		git(dir.path(), &["mv", "a/old.rs", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "moved"]);
		git(dir.path(), &["checkout", "-q", "main"]);
		git(dir.path(), &["merge", "-q", "--no-ff", "--no-commit", "side"]);
		git(dir.path(), &["rm", "-qf", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "merge"]);
		assert_eq!(
			fate(&repo, "a/old.rs"),
			Some(Fate::Deleted { path: String::from("a/old.rs"), rev: held })
		);
	}

	#[test]
	fn another_file_at_the_new_path_is_not_the_moved_one() {
		let (dir, repo) = repo("another");
		let commit = |what: &str| {
			git(dir.path(), &["add", "-A"]);
			git(dir.path(), &["commit", "-qm", what]);
		};
		let new = dir.path().join("new.rs");
		git(dir.path(), &["mv", "a/old.rs", "new.rs"]);
		commit("moved");
		let held = head(&repo);
		fs::remove_file(&new).expect("the file");
		commit("deleted");
		git(dir.path(), &["revert", "--no-edit", "HEAD"]);
		fs::write(&new, "edited\n").expect("the file");
		commit("edited");
		assert_eq!(
			fate(&repo, "a/old.rs"),
			Some(Fate::Moved(String::from("new.rs"))),
			"its delete was undone"
		);

		git(dir.path(), &["reset", "-q", "--hard", &held]);
		fs::remove_file(&new).expect("the file");
		commit("deleted");
		fs::write(&new, "another\n").expect("a file");
		let deleted = Some(Fate::Deleted { path: String::from("new.rs"), rev: held });
		assert_eq!(fate(&repo, "a/old.rs"), deleted, "not in git yet");
		commit("another");
		assert_eq!(fate(&repo, "a/old.rs"), deleted);
	}

	#[test]
	fn a_moved_file_a_merge_kept_is_where_it_moved() {
		let (dir, repo) = repo("kept");
		git(dir.path(), &["branch", "-m", "main"]);
		git(dir.path(), &["mv", "a/old.rs", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "moved"]);
		git(dir.path(), &["checkout", "-qb", "side"]);
		git(dir.path(), &["rm", "-q", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "deleted"]);
		git(dir.path(), &["checkout", "-q", "main"]);
		git(dir.path(), &["merge", "-q", "--no-ff", "--no-commit", "side"]);
		git(dir.path(), &["checkout", "-q", "main", "--", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "merge"]);
		assert_eq!(fate(&repo, "a/old.rs"), Some(Fate::Moved(String::from("new.rs"))));
	}

	#[test]
	fn a_file_that_came_and_went_on_a_merged_branch_is_known() {
		let (dir, repo) = repo("merged");
		let put = |name: &str| {
			fs::write(dir.path().join(name), format!("{name}\n").repeat(9)).expect("a file");
			git(dir.path(), &["add", "-A"]);
			git(dir.path(), &["commit", "-qm", name]);
		};
		git(dir.path(), &["branch", "-m", "main"]);
		git(dir.path(), &["checkout", "-qb", "side"]);
		put("x.rs");
		put("y.rs");
		let held = head(&repo);
		git(dir.path(), &["rm", "-q", "x.rs"]);
		git(dir.path(), &["mv", "y.rs", "z.rs"]);
		git(dir.path(), &["commit", "-qm", "gone"]);
		git(dir.path(), &["checkout", "-q", "main"]);
		put("other.rs");
		git(dir.path(), &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
		assert_eq!(
			fate(&repo, "x.rs"),
			Some(Fate::Deleted { path: String::from("x.rs"), rev: held })
		);
		assert_eq!(fate(&repo, "y.rs"), Some(Fate::Moved(String::from("z.rs"))));
	}

	#[test]
	fn a_folder_has_no_last_version() {
		let (dir, repo) = repo("folder");
		git(dir.path(), &["mv", "a", "b"]);
		assert_eq!(fate(&repo, "a"), None, "moved, not committed");
		git(dir.path(), &["commit", "-qm", "two"]);
		assert_eq!(fate(&repo, "a"), None);
		fs::remove_dir_all(dir.path().join("b")).expect("a folder");
		assert_eq!(fate(&repo, "b"), None, "deleted, not committed");
		git(dir.path(), &["commit", "-qam", "three"]);
		assert_eq!(fate(&repo, "b"), None);
	}

	#[test]
	fn an_unstaged_move_is_the_new_file_with_the_same_text() {
		let (dir, repo) = repo("unstaged");
		let put = |name: &str, text: &str| fs::write(dir.path().join(name), text).expect("a file");
		put("a/empty.rs", "");
		put("empty.rs", "");
		git(dir.path(), &["add", "-A"]);
		git(dir.path(), &["commit", "-qm", "two"]);
		let rev = head(&repo);
		let moved = |path: &str, found: &[&str]| {
			let until = Instant::now() + Duration::from_secs(30);
			let (at, cut) = moved_unstaged(&repo, path, &rev, found, &AtomicBool::new(false), until);
			assert!(!cut, "git had the time");
			at
		};
		fs::rename(dir.path().join("a/old.rs"), dir.path().join("old.rs")).expect("a move");
		put("other.rs", "other");
		assert_eq!(moved("a/old.rs", &["a/kept.rs", "other.rs", "old.rs"]), Some(2));
		assert_eq!(moved("a/old.rs", &["other.rs"]), None, "another text");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt as _;

			for name in ["locked.rs", "shut.rs"] {
				put(name, "locked");
				let none = fs::Permissions::from_mode(0o000);
				fs::set_permissions(dir.path().join(name), none).expect("the mode");
			}
			let found = ["locked.rs", "other.rs", "shut.rs", "old.rs"];
			assert_eq!(moved("a/old.rs", &found), Some(3), "after files that cannot be read");
			assert_eq!(moved("a/old.rs", &found[..3]), None, "only others");
		}
		fs::remove_file(dir.path().join("a/empty.rs")).expect("the file");
		assert_eq!(moved("a/empty.rs", &["empty.rs"]), None, "it was there before");
	}

	#[test]
	fn git_is_not_waited_for_past_the_deadline() {
		let (_dir, repo) = repo("late");
		let (go, now) = (AtomicBool::new(false), Instant::now());
		assert_eq!(of(&repo, "a/gone.rs", &go, now), (None, true));
		let moved = moved_unstaged(&repo, "a/gone.rs", "HEAD", &["gone.rs"], &go, now);
		assert_eq!(moved, (None, true));
	}

	#[cfg(unix)]
	#[test]
	fn a_look_ended_after_a_move_tells_the_version_before_it() {
		use std::{os::unix::fs::PermissionsExt as _, sync::atomic::Ordering};

		let (dir, repo) = repo("ended");
		let held = head(&repo);
		git(dir.path(), &["mv", "a/old.rs", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "moved"]);
		git(dir.path(), &["rm", "-q", "new.rs"]);
		git(dir.path(), &["commit", "-qm", "deleted"]);
		// Its log of the new path tells the pipe that it began and never ends.
		let (pipe, shim) = (dir.path().join(".git/began"), dir.path().join(".git/shim"));
		let made = Command::new("mkfifo").arg(&pipe).status();
		assert!(made.expect("mkfifo runs").success());
		let script = format!(
			"#!/bin/sh\ncase \"$*\" in *' -- new.rs') : > '{}'; exec sleep 600 ;; esac\nexec git \
			 \"$@\"\n",
			pipe.display()
		);
		fs::write(&shim, script).expect("the shim");
		fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("the mode");
		let program = shim.to_str().expect("UTF-8").to_owned();
		let repo = Repo::open(dir.path(), GitConfig { program, ..GitConfig::default() })
			.expect("a repository");
		let cancel = AtomicBool::new(false);
		let until = Instant::now() + Duration::from_secs(30);
		let told = std::thread::scope(|scope| {
			stencil_thread::Builder::new("began", stencil_thread::Qos::User)
				.spawn_scoped(scope, || {
					fs::read(&pipe).expect("the log began");
					cancel.store(true, Ordering::Relaxed);
				})
				.expect("a thread");
			of(&repo, "a/old.rs", &cancel, until)
		});
		let deleted = Fate::Deleted { path: String::from("a/old.rs"), rev: held };
		assert_eq!(told, (Some(deleted), true));
	}
}
