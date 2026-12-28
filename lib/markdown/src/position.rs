//! Link targets that are paths: the path and the position in its file that a
//! link names.

use std::borrow::Cow;

/// Splits `path[:line[:col]]` or `path:start-end` (a range names its first
/// line; a bare `:line[:col]` has an empty path).
pub fn split_position(text: &str) -> (&str, Option<u32>, Option<u32>) {
	let mut parts = text.rsplitn(3, ':');
	let last = parts.next().unwrap_or_default();
	let mid = parts.next();
	let first = parts.next();
	let number = last.parse::<u32>().ok();
	match (first, mid, number) {
		(Some(path), Some(line), Some(col)) if line.parse::<u32>().is_ok() => {
			(path, line.parse().ok(), Some(col))
		},
		(_, Some(_), _) if let Some(line) = number.or_else(|| range_start(last)) => {
			let cut = text.len() - last.len() - 1;
			(&text[..cut], Some(line), None)
		},
		_ => (text, None, None),
	}
}

/// Whether `target` starts with a URL scheme.
///
/// A scheme (RFC 3986) is a letter, then letters, digits, `+`, `-` or `.`,
/// then `:`. A single letter is a
/// Windows drive (`C:\x`, `C:/x`), so a path; so is a file name with an
/// extension and only a position after the colon (`notes.md:3`,
/// `a.rs:10:5`, `a.rs:10-20`, see [`split_position`]): it reads like a
/// scheme, but no URL is a dotted scheme followed by nothing but numbers.
pub fn has_scheme(target: &str) -> bool {
	target.split_once(':').is_some_and(|(scheme, _)| {
		scheme.len() > 1
			&& scheme.starts_with(|c: char| c.is_ascii_alphabetic())
			&& scheme
				.chars()
				.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
			&& !(scheme.contains('.') && file_position(target, scheme))
	})
}

/// Whether `target` is the file name `name` then only a `:line[:col]` or
/// `:start-end` position (and maybe a `#fragment`).
fn file_position(target: &str, name: &str) -> bool {
	let target = target.split_once('#').map_or(target, |(t, _)| t);
	let (path, line, _) = split_position(target);
	line.is_some() && path == name
}

/// The path, line and column a link `href` without a scheme names: the path
/// is `%XX`-decoded, its `:line[:col]` suffix or else the `#L12`, `#L12C4`
/// or `#12` fragment gives the position.
pub fn path_link(href: &str) -> (String, Option<u32>, Option<u32>) {
	let (path, fragment) = href
		.split_once('#')
		.map_or((href, None), |(p, f)| (p, Some(f)));
	let decoded = stencil_encoding::percent::decode_str(path).unwrap_or(Cow::Borrowed(path));
	let (path, line, col) = split_position(&decoded);
	if line.is_some() {
		return (path.to_owned(), line, col);
	}
	let (line, col) = fragment.map_or_default(fragment_position);
	(decoded.into_owned(), line, col)
}

/// The first line of a `start-end` range (`10-20`).
fn range_start(range: &str) -> Option<u32> {
	let (start, end) = range.split_once('-')?;
	end.parse::<u32>().ok()?;
	start.parse().ok()
}

/// The line and column a URL fragment names (`L12`, `L12C4`, `12`, `L12:4`;
/// a range `L10-L20` or `L10-20` names its first line); none for any other
/// fragment.
pub fn fragment_position(fragment: &str) -> (Option<u32>, Option<u32>) {
	let f = fragment.trim_start_matches(['L', 'l']);
	let f = f.split_once('-').map_or(f, |(start, _)| start);
	let (line, col) = f
		.split_once(['C', 'c', ':'])
		.map_or((f, None), |(l, c)| (l, Some(c)));
	(line.parse().ok(), col.and_then(|c| c.parse().ok()))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn positions_split_off_paths() {
		assert_eq!(split_position("src/a.rs"), ("src/a.rs", None, None));
		assert_eq!(split_position("src/a.rs:12"), ("src/a.rs", Some(12), None));
		assert_eq!(split_position("src/a.rs:12:4"), ("src/a.rs", Some(12), Some(4)));
		assert_eq!(split_position(":120"), ("", Some(120), None));
		assert_eq!(split_position(":120:8"), ("", Some(120), Some(8)));
		// A Windows drive or a URL-ish colon stays in the path.
		assert_eq!(split_position("C:/x"), ("C:/x", None, None));
		// A range names its first line; a half range is no position.
		assert_eq!(split_position("src/a.rs:10-20"), ("src/a.rs", Some(10), None));
		assert_eq!(split_position("src/a.rs:10-"), ("src/a.rs:10-", None, None));
	}

	#[test]
	fn links_without_a_scheme_are_paths() {
		assert!(has_scheme("https://stencil.so"));
		assert!(has_scheme("mailto:a@b.c"));
		assert!(has_scheme("file:///a"));
		assert!(!has_scheme("C:/x"));
		assert!(!has_scheme("C:\\x\\y.md"));
		assert!(!has_scheme("./a.md"));
		assert!(!has_scheme("docs/x.md:12"));
		assert!(!has_scheme("~/x"));
		assert!(!has_scheme("a.md#L3"));
		// A file name with a position is a path, not a `notes.md:` scheme.
		assert!(!has_scheme("notes.md:3"));
		assert!(!has_scheme("a.rs:10:5"));
		assert!(!has_scheme("a.rs:10-20"));
		assert!(!has_scheme("a.rs:7#L9"));
		// Schemes with numbers or a dotted name with more than a position stay.
		assert!(has_scheme("tel:5551234"));
		assert!(has_scheme("com.example.app:open"));
		assert!(has_scheme("x.y:1/2"));
	}

	#[test]
	fn path_links_carry_positions_and_escapes() {
		let link = |s| path_link(s);
		assert_eq!(link("./a.md"), ("./a.md".into(), None, None));
		assert_eq!(link("../b.md#L3"), ("../b.md".into(), Some(3), None));
		assert_eq!(link("b.md#L3C4"), ("b.md".into(), Some(3), Some(4)));
		assert_eq!(link("docs/x.md:12"), ("docs/x.md".into(), Some(12), None));
		assert_eq!(link("docs/x.md:12:5"), ("docs/x.md".into(), Some(12), Some(5)));
		assert_eq!(link("my%20docs/a%2Bb.md"), ("my docs/a+b.md".into(), None, None));
		assert_eq!(link("C:/x/y.md:7"), ("C:/x/y.md".into(), Some(7), None));
		assert_eq!(link("C:\\x\\y.md"), ("C:\\x\\y.md".into(), None, None));
		// A heading slug is not a position.
		assert_eq!(link("a.md#install"), ("a.md".into(), None, None));
		// The suffix wins over the fragment.
		assert_eq!(link("a.md:2#L9"), ("a.md".into(), Some(2), None));
		// Ranges open at their first line.
		assert_eq!(link("a.rs#L10-L20"), ("a.rs".into(), Some(10), None));
		assert_eq!(link("a.rs#L10-20"), ("a.rs".into(), Some(10), None));
		assert_eq!(link("a.rs:10-20"), ("a.rs".into(), Some(10), None));
	}
}
