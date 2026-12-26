//! A shell command posts a system notification when the user asked for it and
//! is elsewhere: once it ends after a long run, and while it waits for a
//! password.
#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt as _, path::Path, thread, time::Duration};

use serde_json::Value;
use stencil_harness::{Session, Viewport};
use tern::{settings::agents::AgentSettings, view::Tern};

/// A window in the background whose pane runs a script in a shell's place,
/// which goes on as the test makes the files it waits for.
struct Away<'a> {
	session: Session<Tern>,
	dir:     &'a Path,
}

impl<'a> Away<'a> {
	fn open(name: &str, dir: &'a Path, script: &str, agents: AgentSettings) -> Self {
		let shell = dir.join("shell");
		let until =
			format!("until_file() {{ until [ -e '{}'/$1 ]; do sleep 0.02; done; }}", dir.display());
		fs::write(
			&shell,
			format!(
				"#!/bin/sh\n{until}\nprintf '\\033]133;A\\007$ \\033]133;B\\007'\nuntil_file \
				 start\n{script}\nsleep 60\n"
			),
		)
		.expect("the script");
		fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).expect("executable");
		let mut session = Session::<Tern>::new(Vec::new()).expect("a GPU and a boot");
		let viewport = Viewport { width: 800.0, height: 600.0, scale: 1.0 };
		session
			.open(name, dir.to_path_buf(), viewport, false, "")
			.expect("tern boots");
		let settings = &mut session.app().session.settings;
		shell
			.to_str()
			.expect("test path")
			.clone_into(&mut settings.shell);
		settings.agents = agents;
		let mut window = Self { session, dir };
		window.run("ready");
		window.run("tab new");
		window.go("start");
		window.until("its command runs", |window| window.runs());
		window.run("window-focus off");
		window
	}

	/// Runs control line `line`; panics on an error.
	fn run(&mut self, line: &str) -> Option<Value> {
		let (result, _) = self.session.control(line);
		result.unwrap_or_else(|e| panic!("{line}: {e}"))
	}

	/// Lets the script past the file `name`.
	fn go(&self, name: &str) {
		fs::write(self.dir.join(name), "").expect("the file");
	}

	/// The script takes real time, whatever the window's clock says.
	fn until(&mut self, what: &str, holds: impl Fn(&mut Self) -> bool) {
		for _ in 0..500 {
			if holds(self) {
				return;
			}
			thread::sleep(Duration::from_millis(20));
			self.run("wait 16");
		}
		panic!("never: {what}");
	}

	/// Whether the shell marked a command that has not ended.
	fn runs(&mut self) -> bool {
		self
			.session
			.app()
			.session
			.focused()
			.is_some_and(|pane| pane.commands.running.is_some())
	}

	/// The titles and bodies of the notifications shown.
	fn shown(&mut self) -> Vec<String> {
		let system = self.run("system").expect("an answer");
		let posted = system["notifications"].as_array().expect("a list");
		let text = |n: &Value, key: &str| n[key].as_str().expect("text").to_owned();
		posted
			.iter()
			.map(|n| format!("{}: {}", text(n, "title"), text(n, "body")))
			.collect()
	}
}

/// A build that ends once `end` is there.
const BUILD: &str = r"printf '\033]133;C;cmdline_url=cargo%%20build%%20--token%%20s3cret\007'
until_file end
printf '\033]133;D;0\007'";

#[test]
fn a_long_command_is_told_of_until_its_pane_is_seen() {
	let dir = tempfile::tempdir().expect("a folder");
	let agents = AgentSettings {
		notify_long_command: true,
		long_command_seconds: 5,
		..AgentSettings::default()
	};
	let mut window = Away::open("command-notices", dir.path(), BUILD, agents);
	window.run("wait 6000");
	assert!(window.shown().is_empty(), "it runs on");
	window.go("end");
	window.until("it ended", |window| !window.runs());
	window.run("wait 16");
	let shown = window.shown();
	assert_eq!(shown.len(), 1, "{shown:?}");
	let took = shown[0]
		.strip_prefix("cargo: Finished · ")
		.and_then(|took| took.strip_suffix('s'))
		.and_then(|took| took.parse::<f32>().ok());
	assert!(took.is_some_and(|took| (6.0..60.0).contains(&took)), "{shown:?}");
	window.run("window-focus on");
	window.run("wait 1100");
	assert!(window.shown().is_empty(), "its pane was seen");
}

#[test]
fn a_long_command_says_nothing_by_default() {
	let dir = tempfile::tempdir().expect("a folder");
	let agents = AgentSettings { long_command_seconds: 5, ..AgentSettings::default() };
	let mut window = Away::open("command-default", dir.path(), BUILD, agents);
	window.run("wait 6000");
	window.go("end");
	window.until("it ended", |window| !window.runs());
	window.run("wait 100");
	assert!(window.shown().is_empty());
}

#[test]
fn a_command_that_reads_a_password_is_told_of_until_it_is_answered() {
	const INSTALL: &str = r"printf '\033]133;C;cmdline_url=sudo%%20install\007'
until_file ask
stty -echo
printf 'Password: '
until_file answer
stty echo
printf '\r\ninstalled\r\n'";
	let dir = tempfile::tempdir().expect("a folder");
	let agents = AgentSettings { notify_password: true, ..AgentSettings::default() };
	let mut window = Away::open("password-notices", dir.path(), INSTALL, agents);
	window.run("wait 6000");
	assert!(window.shown().is_empty(), "it works");
	window.go("ask");
	window.until("it asks", |window| {
		window.run("wait 100");
		!window.shown().is_empty()
	});
	assert_eq!(window.shown(), ["install: Waiting for a password"]);
	window.go("answer");
	window.until("it was answered", |window| window.shown().is_empty());
}
