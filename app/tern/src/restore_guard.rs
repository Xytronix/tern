//! Keeps a phone from reopening, launch after launch, what ends it.
//!
//! A phone reopens the chat it showed last by itself. If that ends the app,
//! so does the next launch, before its user can go elsewhere. So a marker
//! stands while the app is in front and its hosts' screens come in, and a
//! launch that finds one ([`Guard::ended_early`]) opens the host list
//! instead of the last chat. Opening a host from there always works.
//!
//! Ended early is only what ends the app in front of its user: the marker
//! goes as the app stops being active, which closing it, quitting it from
//! the app switcher and the system ending it in the background all come
//! after. One of another build (an update) or from before the device last
//! started (it lost power) says nothing either. The marker goes for good
//! once a screen that came was drawn and nothing more came for
//! [`SETTLES_MS`]. While no screen comes (a host out of reach, a chat that
//! sleeps) it stands no longer than that after each host that answers.
//!
//! Desktops have a guard of their own ([`crate::launch_guard`]).

use std::{
	fs, io,
	path::{Path, PathBuf},
	time::{Duration, SystemTime},
};

/// The marker, in the state directory.
const FILE: &str = "restoring";

/// How long after the last screen came a launch counts as good (ms).
const SETTLES_MS: f64 = 10_000.0;

/// What the window has of its remote hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
	/// The hosts that answered.
	pub hosts:   usize,
	/// The screens that came from them.
	pub screens: usize,
}

/// A launch's marker.
#[derive(Debug)]
pub struct Guard {
	path:        PathBuf,
	build:       String,
	ended_early: bool,
	/// The app is in front and receives input.
	active:      bool,
	/// The marker stands.
	marked:      bool,
	/// Screens came and were drawn: no marker any more.
	settled:     bool,
	/// What the window held when that last changed, and when it did; `None`
	/// before the first frame in front.
	held:        Option<(Held, f64)>,
}

impl Guard {
	/// Reads the marker the last launch left, if any. It stays until the app
	/// comes to the front: the system also starts it in the background, where
	/// its user sees nothing of what this launch does about it.
	#[cfg(not(hosts))]
	pub fn start() -> Option<Self> {
		let dir = crate::daemon::state_dir()?;
		let build = crate::commit().unwrap_or(crate::VERSION);
		Some(Self::start_in(&dir, build, SystemTime::now(), uptime()))
	}

	/// [`Self::start`] in `dir` for build `build` at `now`, the device
	/// running since `up`.
	fn start_in(dir: &Path, build: &str, now: SystemTime, up: Option<Duration>) -> Self {
		let path = dir.join(FILE);
		let left = fs::read_to_string(&path).is_ok_and(|of| of == build);
		let this_boot = || {
			let age = fs::metadata(&path)
				.and_then(|m| m.modified())
				.ok()
				.and_then(|at| now.duration_since(at).ok());
			// A clock set back since, or no answer: taken as this boot's.
			age.zip(up).is_none_or(|(age, up)| age <= up)
		};
		let ended_early = left && this_boot();
		Self {
			path,
			build: build.to_owned(),
			ended_early,
			active: false,
			marked: true,
			settled: false,
			held: None,
		}
	}

	/// The last launch ended in front of its user while it restored.
	pub const fn ended_early(&self) -> bool {
		self.ended_early
	}

	/// The app came to the front (`active`) or left it.
	pub fn phase(&mut self, active: bool) {
		if self.active != active {
			self.active = active;
			self.held = None;
			self.mark(false);
		}
	}

	/// A frame at `now` (ms), the window holding `held` of its remote hosts;
	/// `None`: it shows none. When to look again.
	pub fn frame(&mut self, held: Option<Held>, now: f64) -> Option<f64> {
		if self.settled || !self.active {
			return None;
		}
		let Some(held) = held else {
			self.held = None;
			self.mark(false);
			return None;
		};
		let since = match self.held {
			Some((last, since)) if last == held => since,
			_ => {
				self.held = Some((held, now));
				now
			},
		};
		let settles = since + SETTLES_MS;
		let restoring = now < settles;
		self.mark(restoring);
		self.settled = !restoring && held.screens > 0;
		restoring.then_some(settles)
	}

	/// Puts the marker up (`on`) or takes it away.
	fn mark(&mut self, on: bool) {
		if self.marked == on {
			return;
		}
		let done = if on {
			self
				.path
				.parent()
				.map_or(Ok(()), fs::create_dir_all)
				.and_then(|()| fs::write(&self.path, &self.build))
		} else {
			fs::remove_file(&self.path).or_else(|error| {
				if error.kind() == io::ErrorKind::NotFound {
					Ok(())
				} else {
					Err(error)
				}
			})
		};
		if let Err(error) = done {
			tracing::warn!(%error, on, "cannot mark the launch");
		}
		// Not tried again each frame.
		self.marked = on;
	}
}

/// How long the device has been running, sleep included.
#[cfg(not(hosts))]
fn uptime() -> Option<Duration> {
	#[cfg(target_os = "android")]
	const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
	// Apple's goes on while the device sleeps.
	#[cfg(not(target_os = "android"))]
	const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
	let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
	// SAFETY: `clock_gettime` writes a `timespec` through a valid pointer.
	let failed = unsafe { libc::clock_gettime(CLOCK, &raw mut time) } != 0;
	(!failed).then(|| Duration::from_secs(u64::try_from(time.tv_sec).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
	use super::*;

	const DAY: Duration = Duration::from_hours(24);

	fn launch(dir: &Path) -> Guard {
		Guard::start_in(dir, "one", SystemTime::now(), Some(DAY))
	}

	/// A host that answered, and `screens` from it.
	const fn screens(screens: usize) -> Held {
		Held { hosts: 1, screens }
	}

	/// A launch in front of its user whose first screens came at 1000 ms.
	fn restoring(dir: &Path) -> Guard {
		let mut guard = launch(dir);
		guard.phase(true);
		guard.frame(Some(screens(0)), 0.0);
		guard.frame(Some(screens(1)), 1000.0);
		guard
	}

	#[test]
	fn an_end_in_front_while_restoring_counts_once() {
		let dir = tempfile::tempdir().unwrap();
		assert!(!launch(dir.path()).ended_early(), "the first launch");
		drop(restoring(dir.path()));
		assert!(launch(dir.path()).ended_early());
		let mut guard = launch(dir.path());
		assert!(guard.ended_early(), "started in the background, it told nobody");
		guard.phase(false);
		drop(guard);
		let mut guard = launch(dir.path());
		assert!(guard.ended_early());
		guard.phase(true);
		drop(guard);
		assert!(!launch(dir.path()).ended_early(), "nothing was restored since");
	}

	#[test]
	fn an_end_before_any_screen_came_counts() {
		let dir = tempfile::tempdir().unwrap();
		let mut guard = launch(dir.path());
		guard.phase(true);
		guard.frame(Some(screens(0)), 0.0);
		drop(guard);
		assert!(launch(dir.path()).ended_early());
	}

	/// Closing it, quitting it from the app switcher, a sheet over it and the
	/// system ending it in the background: it stops being active first.
	#[test]
	fn an_end_away_from_the_front_does_not_count() {
		let dir = tempfile::tempdir().unwrap();
		let mut guard = restoring(dir.path());
		guard.phase(false);
		guard.frame(Some(screens(2)), 1500.0);
		drop(guard);
		assert!(!launch(dir.path()).ended_early());
		// Back in front it restores on, and counts again.
		let mut guard = restoring(dir.path());
		guard.phase(false);
		guard.phase(true);
		guard.frame(Some(screens(2)), 2000.0);
		drop(guard);
		assert!(launch(dir.path()).ended_early());
	}

	#[test]
	fn an_end_never_in_front_does_not_count() {
		let dir = tempfile::tempdir().unwrap();
		let mut guard = launch(dir.path());
		guard.frame(Some(screens(3)), 0.0);
		drop(guard);
		assert!(!launch(dir.path()).ended_early());
	}

	#[test]
	fn an_update_or_a_device_that_restarted_does_not_count() {
		let dir = tempfile::tempdir().unwrap();
		drop(restoring(dir.path()));
		let now = SystemTime::now();
		assert!(!Guard::start_in(dir.path(), "two", now, Some(DAY)).ended_early());
		drop(restoring(dir.path()));
		// It lost power an hour ago and has run for a minute.
		let (later, up) = (now + Duration::from_hours(1), Duration::from_mins(1));
		assert!(!Guard::start_in(dir.path(), "one", later, Some(up)).ended_early());
	}

	#[test]
	fn a_launch_is_good_once_the_last_screen_stayed_a_while() {
		let dir = tempfile::tempdir().unwrap();
		let mut guard = restoring(dir.path());
		assert_eq!(guard.frame(Some(screens(2)), 9000.0), Some(9000.0 + SETTLES_MS));
		assert_eq!(guard.frame(Some(screens(2)), 9000.0 + SETTLES_MS), None);
		guard.frame(Some(screens(3)), 60_000.0);
		drop(guard);
		assert!(!launch(dir.path()).ended_early());
	}

	#[test]
	fn a_host_opened_from_the_list_is_watched_too() {
		let dir = tempfile::tempdir().unwrap();
		drop(restoring(dir.path()));
		let mut guard = launch(dir.path());
		assert!(guard.ended_early());
		guard.phase(true);
		assert_eq!(guard.frame(None, 0.0), None);
		assert!(!dir.path().join(FILE).exists(), "the list alone restores nothing");
		guard.frame(Some(screens(1)), 5000.0);
		drop(guard);
		assert!(launch(dir.path()).ended_early());
	}
	/// A host out of reach, then one that answers with only sleeping chats:
	/// the marker does not stand for as long as the app is open.
	#[test]
	fn a_launch_without_a_screen_does_not_wait_for_one() {
		let dir = tempfile::tempdir().unwrap();
		let marked = || dir.path().join(FILE).exists();
		let mut guard = launch(dir.path());
		guard.phase(true);
		let none = Some(Held { hosts: 0, screens: 0 });
		assert_eq!(guard.frame(none, 500.0), Some(500.0 + SETTLES_MS));
		assert!(marked());
		assert_eq!(guard.frame(none, 500.0 + SETTLES_MS), None);
		assert!(!marked());
		guard.frame(Some(screens(0)), 60_000.0);
		assert!(marked(), "the host answers: its screens may come now");
		guard.frame(Some(screens(0)), 60_000.0 + SETTLES_MS);
		assert!(!marked());
		guard.frame(Some(screens(1)), 90_000.0);
		assert!(marked());
	}
}
