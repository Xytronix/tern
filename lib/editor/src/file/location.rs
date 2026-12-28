//! The location field and the paths it reads.

use stencil_markdown::split_position;

use super::*;

/// Leaves the location field: the location shows as text again.
pub(super) fn close_location(ui: &mut UiDocument, root: NodeId) {
	FileHandle::from_root(root).with_view(ui, |ui, view| {
		ui.remove_class(view.head.bar, "loc-edit");
	});
}

/// The location field's keys: ⏎ opens the typed path in this block, or
/// goes to `:line[:col]`; Esc puts the path back. Either way the text takes
/// focus again.
pub(super) fn location_key(ui: &mut UiDocument, root: NodeId, ev: &mut Event) {
	let key = ev.key;
	let Some((bar, field)) =
		FileHandle::from_root(root).with_view(ui, |_, view| (view.head.bar, view.head.loc_in))
	else {
		return;
	};
	match key {
		Some(Key::Enter) => {
			ev.prevent();
			let text = ui.input_value(field).to_owned();
			ui.remove_class(bar, "loc-edit");
			FileHandle::from_root(root).with_view(ui, |ui, view| {
				view.focus(ui);
			});
			if let Some(target) = location_target(&text) {
				ui.emit(root, EditorAction::Open { target, mods: stencil_ui::Modifiers::default() });
			}
		},
		Some(Key::Escape) => {
			ev.prevent();
			ev.stop();
			ui.remove_class(bar, "loc-edit");
			FileHandle::from_root(root).with_view(ui, |ui, view| {
				view.focus(ui);
			});
		},
		_ => {},
	}
}

/// What the location field's text asks for: `:line[:col]` in this file,
/// else a path (with an optional `:line[:col]` suffix).
pub fn location_target(text: &str) -> Option<OpenTarget> {
	let text = text.trim();
	if text.is_empty() {
		return None;
	}
	let (path, line, col) = split_position(text);
	Some(OpenTarget::Path { path: path.to_owned(), line, col, fragment: None })
}

/// A `file://` URL's path as a local path: on Windows `/C:/x` (or `/C:\x`)
/// names the drive's `C:/x`.
pub fn drive_path(path: &str) -> &str {
	let bytes = path.as_bytes();
	if bytes.len() >= 3
		&& bytes[0] == b'/'
		&& bytes[1].is_ascii_alphabetic()
		&& bytes[2] == b':'
		&& bytes.get(3).is_none_or(|&b| b == b'/' || b == b'\\')
	{
		&path[1..]
	} else {
		path
	}
}
