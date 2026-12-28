use super::*;

#[test]
fn mode_control_follows_kind_and_mode() {
	// Another kind's options never linger: an image offers none, a
	// Markdown file its own, and hex steps the control aside.
	assert!(chrome(Kind::Image, Mode::Image, true).modes.is_empty());
	assert!(chrome(Kind::Image, Mode::Image, true).tools);
	assert_eq!(chrome(Kind::Markdown, Mode::Rendered, true).modes, &[Mode::Rendered, Mode::Source]);
	assert!(!chrome(Kind::Markdown, Mode::Rendered, true).tools);
	assert_eq!(chrome(Kind::Vector, Mode::Source, true).modes, &[Mode::Image, Mode::Source]);
	assert!(!chrome(Kind::Vector, Mode::Source, true).tools);
	assert!(chrome(Kind::Markdown, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Code, Mode::Text, true).modes.is_empty());
	assert!(chrome(Kind::Pdf, Mode::Pdf, true).modes.is_empty());
	assert!(chrome(Kind::Pdf, Mode::Pdf, true).tools);
	assert_eq!(chrome(Kind::Markup, Mode::Rendered, true).modes, &[Mode::Rendered, Mode::Source]);
	assert_eq!(chrome(Kind::Markup, Mode::Source, false).modes, &[Mode::Source, Mode::Rendered]);
	assert!(!chrome(Kind::Markup, Mode::Rendered, true).tools);
	assert!(chrome(Kind::Markup, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Archive, Mode::Archive, true).modes.is_empty());
	assert!(!chrome(Kind::Archive, Mode::Archive, true).tools);
	assert_eq!(chrome(Kind::Diagram, Mode::Diagram, true).modes, &[Mode::Diagram, Mode::Source]);
	assert_eq!(chrome(Kind::Diagram, Mode::Source, false).modes, &[Mode::Diagram, Mode::Source]);
	assert!(!chrome(Kind::Diagram, Mode::Diagram, true).tools);
	assert!(chrome(Kind::Diagram, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Slides, Mode::Slides, true).modes.is_empty());
	assert!(chrome(Kind::Slides, Mode::Slides, true).tools);
	assert!(chrome(Kind::Slides, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Font, Mode::Font, true).modes.is_empty());
	assert!(!chrome(Kind::Font, Mode::Font, true).tools);
	assert!(chrome(Kind::Font, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Audio, Mode::Audio, true).modes.is_empty());
	assert!(!chrome(Kind::Audio, Mode::Audio, true).tools);
	assert!(chrome(Kind::Audio, Mode::Hex, true).modes.is_empty());
	assert!(chrome(Kind::Video, Mode::Video, true).modes.is_empty());
	assert!(!chrome(Kind::Video, Mode::Video, true).tools);
	assert!(chrome(Kind::Video, Mode::Hex, true).modes.is_empty());
}

#[test]
fn data_kinds_offer_their_views() {
	// The structured view leads; Source stays one click away; hex steps
	// the control aside.
	let both = &[Mode::Outline, Mode::Source];
	assert_eq!(chrome(Kind::Data, Mode::Source, false).modes, both);
	assert_eq!(chrome(Kind::Data, Mode::Outline, false).modes, both);
	assert!(chrome(Kind::Data, Mode::Hex, false).modes.is_empty());
	let manifest = &[Mode::Form, Mode::Outline, Mode::Source];
	assert_eq!(chrome(Kind::Manifest, Mode::Form, false).modes, manifest);
	assert_eq!(chrome(Kind::Manifest, Mode::Outline, false).modes, manifest);
	assert_eq!(chrome(Kind::Lockfile, Mode::Packages, false).modes, &[Mode::Packages, Mode::Source]);
	// Ignore and attributes files lead with their rules; hex is a `⋯` row.
	assert_eq!(chrome(Kind::Rules, Mode::Rules, false).modes, &[Mode::Rules, Mode::Source]);
	assert_eq!(chrome(Kind::Rules, Mode::Source, false).modes, &[Mode::Rules, Mode::Source]);
	assert!(chrome(Kind::Rules, Mode::Hex, false).modes.is_empty());
	// A justfile's Form is its recipes.
	assert_eq!(chrome(Kind::Tasks, Mode::Form, false).modes, &[Mode::Form, Mode::Source]);
	assert_eq!(mode_label(Kind::Tasks, Mode::Form), "Recipes");
	assert_eq!(mode_label(Kind::Manifest, Mode::Form), "Form");
	// Binary data has one everyday view: no control at all.
	assert!(
		chrome(Kind::BinaryData, Mode::Outline, false)
			.modes
			.is_empty()
	);
	assert!(chrome(Kind::BinaryData, Mode::Hex, false).modes.is_empty());
	for kind in
		[Kind::Data, Kind::Manifest, Kind::Lockfile, Kind::BinaryData, Kind::Tasks, Kind::Rules]
	{
		assert!(!chrome(kind, kind.default_mode(false), false).tools);
	}
}

#[test]
fn file_url_drive_paths_lose_the_leading_slash() {
	assert_eq!(drive_path("/C:/Users/me"), "C:/Users/me");
	assert_eq!(drive_path("/c:"), "c:");
	assert_eq!(drive_path("/usr/bin"), "/usr/bin");
	assert_eq!(drive_path("/C:foo"), "/C:foo");
	assert_eq!(drive_path(r"/C:\Users\me"), r"C:\Users\me");
}

#[test]
fn sizes_read_like_finder() {
	assert_eq!(human_size(812), "812 B");
	assert_eq!(human_size(2_400), "2.4 KB");
	assert_eq!(human_size(18_000_000), "18 MB");
	assert_eq!(human_size(1_200_000_000), "1.2 GB");
}
