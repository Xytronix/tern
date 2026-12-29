//! Web URLs in terminal text with Chinese or Japanese sentence marks and
//! brackets against or inside them.

use stencil_term::Screen;

const MARKS: &str =
	"“”　、。〈〉《》「」『』【】〔〕〖〗〘〙〚〛〝〞〟！（），．：；？［］｛｝｟｠｡｢｣､";

/// The columns `ch` takes.
fn width(ch: char) -> u16 {
	if ch.is_ascii() || "“”｡｢｣､".contains(ch) {
		1
	} else {
		2
	}
}

/// `text` on a screen of `cols` columns, and the row and column of each of its
/// characters.
fn draw(text: &str, cols: u16) -> (Screen, Vec<(u16, u16)>) {
	let mut screen = Screen::new(cols, 16);
	screen.feed(text.as_bytes());
	let (mut row, mut col) = (0, 0);
	let cells = text
		.chars()
		.map(|ch| {
			if col + width(ch) > cols {
				(row, col) = (row + 1, 0);
			}
			let at = (row, col);
			col += width(ch);
			at
		})
		.collect();
	(screen, cells)
}

/// The URL each character of `text` opens on a screen of `cols` columns; both
/// columns of a wide one open the same.
fn opened(text: &str, cols: u16) -> Vec<Option<String>> {
	let (screen, cells) = draw(text, cols);
	let url_at = |row, col| screen.url_at(row, col).map(|link| link.url);
	text
		.chars()
		.zip(cells)
		.map(|(ch, (row, col))| {
			let url = url_at(row, col);
			assert_eq!(url_at(row, col + width(ch) - 1), url, "{text} at {row}:{col}");
			url
		})
		.collect()
}

/// The cells of each of `urls`, which `text` holds in this order, open it, and
/// no other cell opens anything.
fn only(text: &str, urls: &[&str]) {
	let mut expected = vec![None; text.chars().count()];
	let mut from = 0;
	for url in urls {
		let at = from + text[from..].find(url).expect("the URL is in the text");
		from = at + url.len();
		let start = text[..at].chars().count();
		let opens = if url.contains("://") {
			(*url).to_owned()
		} else {
			format!("http://{url}")
		};
		expected[start..start + url.chars().count()].fill(Some(opens));
	}
	assert_eq!(opened(text, 120), expected, "{text}");
}

#[test]
fn a_mark_ends_a_web_url() {
	for mark in MARKS.chars() {
		only(&format!("见 https://a.example/x{mark}然后"), &["https://a.example/x"]);
		only(&format!("https://a.example{mark}然后"), &["https://a.example"]);
		only(&format!("https://a.example/x{mark}"), &["https://a.example/x"]);
	}
	for (text, url) in [
		("（https://a.example/a_(b)）然后", "https://a.example/a_(b)"),
		("(https://a.example/a。然后) b", "https://a.example/a"),
		("https://a.example/ガイド・入門。次へ", "https://a.example/ガイド・入門"),
		("https://a.example/%E3%80%82?q=1#节。然后", "https://a.example/%E3%80%82?q=1#节"),
		("https://a.example/a.。然后", "https://a.example/a"),
		("https://a.example?q。b.example/x", "https://a.example?q"),
		("https://a.example/x。b.example/x", "https://a.example/x"),
		("（www.a.example/a）然后", "www.a.example/a"),
		("在 localhost:3000。然后", "localhost:3000"),
	] {
		only(text, &[url]);
	}
}

#[test]
fn a_mark_after_a_whole_host_ends_the_url() {
	for (host, after) in [
		("a.example", "。然后继续下一步"),
		("a.example", "．然后（见下）"),
		("a.example", "｡然后。再继续"),
		("a.example", "。"),
		("a.example", "。』"),
		("a.example", "。详见README.md"),
		("a.example", "，b.example/x"),
		("a.example:8080", "。然后"),
		("localhost", "。然后"),
		("localhost:3000", "，然后"),
		("127.0.0.1", "。然后"),
		("[::1]", "。然后"),
		("[::1]:80", "，然后"),
	] {
		let url = format!("https://{host}");
		for before in ["", "见。", "（"] {
			only(&format!("{before}{url}{after}"), &[&url]);
		}
	}
}

/// Cutting at the mark, or not, could open another host than meant.
#[test]
fn an_unclear_host_has_no_link() {
	for text in [
		"https://a.example，@b.example/",
		"https://a.example。@b.example/",
		"https://a.example（x）@b.example/",
		"https://a.example@，b.example/",
		"https://a.example。b.example/docs",
		"https://a.example．b.example",
		"https://a.example｡b.example:8080/docs",
		"https://a.example。Then",
		"https://a.example。README.md",
		"https://a.example。localhost:3000/x",
		"https://a.example。%65xample/x",
		"https://a.example。.github/x",
		"https://a.example。/x",
		"https://a.example。?，真的",
		"https://a.example。#。』，真的",
		"https://a.example。中国/x",
		"https://a.example。例子。中国/x",
		"https://a.example。例え:8080",
		"https://me@a.example。然后",
		"https://localhost。Then",
		"https://例え。jp",
		"https://例え。jp/x",
		"https://例子。中国",
		"https://example。com",
		"https://www。example。com/x",
		"https://intranet。然后",
		"https://intranet，然后",
		"https://，然后",
		"https://。b.example/x",
		"https://[::1，然后",
		"https://a.example:port，然后",
		"www.a.example，@b.example/",
		"www.a.example。com",
		"www。a。example",
	] {
		for before in ["", "见 ", "（"] {
			only(&format!("{before}{text}"), &[]);
		}
	}
}

#[test]
fn urls_next_to_each_other_open_their_own_host() {
	for (text, urls) in [
		("https://a.example/x，https://b.example/y。", vec![
			"https://a.example/x",
			"https://b.example/y",
		]),
		("https://a.example，https://b.example/y。然后", vec![
			"https://a.example",
			"https://b.example/y",
		]),
		("https://a.example。然后https://b.example/x", vec![
			"https://a.example",
			"https://b.example/x",
		]),
		("https://a.example/x。www.b.example/y，localhost:80。", vec![
			"https://a.example/x",
			"www.b.example/y",
			"localhost:80",
		]),
		("(https://a.example)，www.b.example/y", vec!["https://a.example", "www.b.example/y"]),
		("https://a.example/x，ftp://b.example/报告（终稿）.txt", vec![
			"https://a.example/x",
			"ftp://b.example/报告（终稿）.txt",
		]),
		// Nothing starts a new URL inside a word or an unclear host.
		("https://a.example/x，见www.b.example", vec!["https://a.example/x"]),
		("https://a.example。中国/x，https://b.example/y", vec!["https://b.example/y"]),
		("https://a.example，www.b.example，@c.example/", vec![]),
	] {
		only(text, &urls);
	}
}

/// Two URLs with no mark between them read as without the mark after them: the
/// first runs on, and each cell of the second opens the second.
#[test]
fn a_url_against_another_keeps_its_host_before_a_mark() {
	let second = "https://b.example/y";
	for between in ["和", ","] {
		for after in ["。", "。然后", ",。然后"] {
			let text = format!("请看https://a.example/x{between}{second}{after}");
			let cells = opened(&text, 120);
			let start = text[..text.find(second).unwrap()].chars().count();
			for cell in &cells[start..start + second.len()] {
				assert_eq!(cell.as_deref(), Some(second), "{text}");
			}
			for cell in &cells[2..start] {
				let url = cell.as_deref().expect("a link");
				assert!(url.starts_with("https://a.example/x"), "{text}: {url}");
				assert!(!url.contains('。'), "{text}: {url}");
			}
		}
	}
}

#[test]
fn a_selection_with_a_mark_inside_is_no_web_url() {
	let screen = Screen::new(80, 1);
	for text in [
		"https://a.example，@b.example/",
		"https://a.example。然后",
		"https://a.example/x。然后",
		"https://例子。中国",
		"www.a.example/x。然后",
	] {
		assert_eq!(screen.url_of(text), None, "{text}");
	}
	for (text, url) in [
		("https://a.example。", "https://a.example"),
		("www.a.example/x）。", "http://www.a.example/x"),
		("file:///tmp/报告（终稿）.txt", "file:///tmp/报告（终稿）.txt"),
	] {
		assert_eq!(screen.url_of(text).as_deref(), Some(url), "{text}");
	}
}

/// `news://` and `http://` are as long, and only the second is a web URL: with
/// it swapped in, a text shows what is detected before a mark ends it.
#[test]
fn generated_texts_only_shorten_links() {
	const PIECES: [&str; 13] = [
		"http://a.example",
		"http://b.example/y",
		"www.c.example/z",
		"(http://[::1]:80",
		"，",
		"。",
		"）",
		"然后",
		"中国/x",
		"@d.example",
		"word)",
		" ",
		".",
	];
	let count = PIECES.len();
	for n in 0..count.pow(3) {
		let text = [n / count / count, n / count % count, n % count, 5, 0].map(|i| PIECES[i]);
		// Half of them without the last mark and URL.
		let text = text[..if n % 2 == 0 { 3 } else { 5 }].concat();
		let chars: Vec<char> = text.chars().collect();
		for cols in [23, 100] {
			let found = opened(&text, cols);
			let unmarked = opened(&text.replace("http://", "news://"), cols);
			for (at, (url, before)) in found.iter().zip(&unmarked).enumerate() {
				let context = || format!("{text} at {cols} columns, character {at}");
				let before = before.as_ref().map(|url| url.replace("news://", "http://"));
				if !text.contains(|ch| MARKS.contains(ch)) {
					assert_eq!(*url, before, "{}", context());
				}
				let Some(url) = url else { continue };
				assert!(!url.contains(|ch| MARKS.contains(ch)), "{}: {url}", context());
				// The cell is one of the URL's own, as the text shows it.
				let shown = |url: &str| {
					let url: Vec<char> = url.chars().collect();
					(0..=at).any(|start| at < start + url.len() && chars[start..].starts_with(&url))
				};
				assert!(
					shown(url) || url.strip_prefix("http://").is_some_and(shown),
					"{}: {url}",
					context()
				);
			}
		}
	}
}

/// Other schemes keep the marks, as a file's name may hold one. Some cells of
/// `file:///` itself open nothing, with or without a mark.
#[test]
fn other_schemes_keep_their_marks() {
	for url in ["file:///报告（终稿）.txt", "file:///tmp/报告，www.txt", "ftp://a.example。然后"]
	{
		let cells = opened(&format!("见 {url} ok"), 120);
		for (at, cell) in cells.iter().enumerate().skip(10) {
			let expected = (at < 2 + url.chars().count()).then_some(url);
			assert_eq!(cell.as_deref(), expected, "{url}, character {at}");
		}
	}
}

/// The first row's cells open the whole link, whatever the width; later rows
/// open nothing, as without a mark.
#[test]
fn wrapped_links_end_before_a_mark() {
	for (text, expected) in [
		("https://a.example/a/b/c。然后继续", Some("https://a.example/a/b/c")),
		("https://a.example/a/b/c，www", Some("https://a.example/a/b/c")),
		("https://a.example/a/b/c/d/e，@b.example/", Some("https://a.example/a/b/c/d/e")),
	] {
		for cols in 13..45 {
			let (_, cells) = draw(text, cols);
			for ((at, url), (row, _)) in opened(text, cols).iter().enumerate().zip(cells) {
				let expected = expected.filter(|url| row == 0 && at < url.len());
				assert_eq!(url.as_deref(), expected, "{text} at {cols} columns, character {at}");
			}
		}
	}
	let text = "https://a.example，@b.example/";
	for cols in 19..30 {
		assert!(opened(text, cols).iter().all(Option::is_none), "{text} at {cols} columns");
	}
}
