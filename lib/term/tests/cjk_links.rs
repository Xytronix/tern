//! URLs in terminal text with Chinese or Japanese sentence marks and brackets
//! against or inside them.

use stencil_term::Screen;

/// The URLs under the columns of a row showing `text`, in order; `None`
/// between them.
fn along(text: &str) -> Vec<Option<String>> {
	let mut screen = Screen::new(80, 2);
	screen.feed(text.as_bytes());
	let mut found: Vec<_> = (0..80)
		.map(|col| screen.url_at(0, col).map(|u| u.url))
		.collect();
	found.dedup();
	found
}

#[test]
fn chinese_and_japanese_marks_end_a_url() {
	let url = "https://example.com/a";
	for text in [
		"见 https://example.com/a。然后继续",
		"见 https://example.com/a，然后继续",
		"見て https://example.com/a、次へ",
		"（https://example.com/a）然后",
		"「https://example.com/a」と『次』",
		"【https://example.com/a】《书》",
		"“https://example.com/a”然后",
		"见：https://example.com/a；然后！",
		"https://example.com/a（说明）",
	] {
		let links: Vec<_> = along(text).into_iter().flatten().collect();
		assert_eq!(links, [url], "{text}");
	}
	for ch in
		"“”　、。〈〉《》「」『』【】〔〕〖〗〘〙〚〛〝〞〟！（），．：；？［］｛｝｟｠｡｢｣､".chars()
	{
		assert_eq!(along(&format!("{url}{ch}然后")), [Some(url.to_owned()), None], "{ch}");
	}
	// Both of two URLs with only a mark between them.
	assert_eq!(along("https://example.com/a，https://example.com/b。"), [
		Some(url.to_owned()),
		None,
		Some("https://example.com/b".to_owned()),
		None
	]);
	for (text, url) in [
		("（www.example.com/a）然后", "http://www.example.com/a"),
		("在 localhost:3000。然后", "http://localhost:3000"),
		// Balanced brackets, letters and encoded marks stay.
		("（https://example.com/a_(b)）然后", "https://example.com/a_(b)"),
		("https://example.com/a_(b)（说明）", "https://example.com/a_(b)"),
		("https://example.com/ガイド・入門。次へ", "https://example.com/ガイド・入門"),
		(
			"https://example.com/%E3%80%82?q=%EF%BC%8C#节。然后",
			"https://example.com/%E3%80%82?q=%EF%BC%8C#节",
		),
	] {
		let links: Vec<_> = along(text).into_iter().flatten().collect();
		assert_eq!(links, [url], "{text}");
	}
	// A short host links whole, from its scheme's first letter on.
	for url in ["http://t.co", "https://t.co", "ftp://a.b"] {
		assert_eq!(along(&format!("{url}。然后")), [Some(url.to_owned()), None], "{url}");
	}
	let screen = Screen::new(30, 1);
	assert_eq!(screen.url_of("https://example.com/a。").as_deref(), Some(url));
}

/// An address that holds a mark unencoded is cut there: nothing tells it
/// from the text's, unless a selection gives its end. A file's name may
/// hold one, so a `file://` URL is not cut.
#[test]
fn a_mark_inside_an_address_ends_it_but_not_a_selected_or_file_url() {
	let web = "https://example.com/wiki/你好，世界";
	assert_eq!(along(&format!("{web} ok")), [
		Some("https://example.com/wiki/你好".to_owned()),
		None
	]);
	let file = "file:///tmp/报告（终稿）.txt";
	assert_eq!(along(&format!("{file} ok")), [Some(file.to_owned()), None]);
	let screen = Screen::new(30, 1);
	for url in [web, file] {
		assert_eq!(screen.url_of(url).as_deref(), Some(url));
	}
}

/// A web address beside a file: the mark frees the cells after it for
/// the usual path lookup, or for a second URL whose name keeps its marks.
#[test]
fn a_web_url_stops_before_a_file() {
	let web = "http://localhost:3000/x";
	let file = "file:///tmp/报告（终稿）.txt";
	assert_eq!(along("localhost:3000/x；src/main.rs"), [Some(web.to_owned()), None]);
	assert_eq!(along(&format!("localhost:3000/x；{file} ")), [
		Some(web.to_owned()),
		None,
		Some(file.to_owned()),
		None
	]);
}

#[test]
fn a_wrapped_url_ends_at_a_mark_on_its_last_row() {
	let url = "https://example.com/a/b/c";
	// The mark in the middle of the second row, then at its start.
	for (cols, after) in [(20, 7), (25, 2)] {
		let mut screen = Screen::new(cols, 3);
		screen.feed(format!("{url}。然后").as_bytes());
		assert_eq!(screen.url_at(0, 9).map(|u| u.url).as_deref(), Some(url), "{cols} columns");
		assert_eq!(screen.url_at(1, after), None, "{cols} columns");
	}
	let mut screen = Screen::new(20, 3);
	let file = "file:///tmp/a/b/c/d/报告（终稿）.txt";
	screen.feed(file.as_bytes());
	assert_eq!(screen.url_at(0, 9).map(|u| u.url).as_deref(), Some(file));
}

/// The links along `text`, as (URL, first column, last column).
fn spans(text: &str) -> Vec<(String, u16, u16)> {
	let mut screen = Screen::new(80, 2);
	screen.feed(text.as_bytes());
	let mut found: Vec<(String, u16, u16)> = Vec::new();
	for col in 0..80 {
		let Some(link) = screen.url_at(0, col) else {
			continue;
		};
		match found.last_mut() {
			Some((url, _, last)) if *url == link.url && *last + 1 == col => *last = col,
			_ => found.push((link.url, col, col)),
		}
	}
	found
}

/// A URL that `text` holds, with the columns it takes there.
fn placed(text: &str, url: &str) -> (String, u16, u16) {
	let width = |text: &str| {
		text
			.chars()
			.map(|ch| if ch.is_ascii() || ch == '｡' { 1 } else { 2 })
			.sum::<u16>()
	};
	let start = width(&text[..text.find(url).expect("the URL is in the text")]);
	(url.to_owned(), start, start + width(url) - 1)
}

/// `。`, `．` and `｡` separate a host's labels too: cutting there would open
/// another host.
#[test]
fn a_label_separator_inside_a_host_does_not_end_the_url() {
	for url in [
		"https://example.com。example.net/docs",
		"https://example.com．example.net/docs",
		"https://example.com｡example.net/docs",
		"https://example.com。example.net",
		"https://example.com。_x.example.net",
		"https://example.com。-x.example.net/docs",
		"https://example.com。例え.jp",
		"https://example.com。例え。jp",
		"https://example.com。例え。例え。jp/x",
		"https://example.com。%65xample.net/docs",
		"https://a。b。example/docs",
		"https://例え。jp/x",
		"https://例え。jp",
		"https://例え。テスト/x",
		"https://例え。テスト",
		"https://www.例え。テスト",
		"https://例え。例え。テスト/x",
		"https://example.com。例え/x",
		"https://example.com。例え?q=1",
		"https://example.com。例え#x",
		"https://example.com。例え:8080",
		"https://example.com。例え:8080/x",
		"https://example。com:8080/x",
		"https://user。name@example.net/x",
		"https://user.name。名@example.net/x",
		"https://user.name:80。x@example.net/x",
		"https://user.name。@example.net/x",
		"ftp://a。b.example",
		// These may be a sentence's end too, but the part before the mark
		// may be another host.
		"https://example.com。Then",
		"https://example.com。然后看src/main.rs",
		"https://example.com。www.example.net/x",
		"https://例え.テスト。次へ",
		"https://sub.例え。テスト",
		"https://intranet。然后",
	] {
		for (before, after) in [("", ""), ("见。", " ok"), ("（", "）然后"), ("(", ") a/b")] {
			let text = format!("{before}{url}{after}");
			assert_eq!(spans(&text), [placed(&text, url)], "{text}");
		}
	}
}

#[test]
fn a_port_after_a_label_separator_tells_a_host_before_punctuation() {
	let url = "https://example.com。例え:8080";
	for after in ["。", "。然后", "，然后", ".", " ok"] {
		let text = format!("{url}{after}");
		let first = spans(&text).into_iter().next().map(|(url, ..)| url);
		assert!(first.is_some_and(|found| found.starts_with(url)), "{text}");
	}
	assert_eq!(spans(&format!("{url})")), [placed(&format!("{url})"), &format!("{url})"))]);
}

#[test]
fn a_label_separator_after_a_host_ends_the_url() {
	for (url, after) in [
		("https://example.com", "。然后继续下一步"),
		("https://example.com", "．然后继续下一步"),
		("https://example.com", "｡然后继续下一步"),
		("https://example.com/docs", "。然后继续下一步"),
		("https://example.com/docs", "。example.net/x"),
		("https://example.com?q", "。example.net/x"),
		("https://example.com#x", "。example.net/x"),
		("https://example.com", "。然后（src/main.rs）"),
		("https://example.com", "。然后。再继续"),
		("https://example.com", "。版本1.2发布"),
		("https://example.com", "。好吗?"),
		("https://example.com", "。好吗?。再继续"),
		("https://example.com", "。"),
		("https://example.com", "。/docs"),
		("https://example.com", "。』"),
		("https://localhost", "。然后"),
		("https://localhost:3000", "。然后"),
		("https://localhost:3000", "。Then"),
		("https://localhost:3000", "。然后看src/main.rs"),
		("https://[::1]", "。然后"),
		("https://[::1]:80", "。然后"),
		("https://127.0.0.1", "。然后"),
		("https://me@example.com", "。然后"),
		("https://例え.jp", "。次へ"),
		("https://例え。jp", "。次へ"),
		("https://例え。テスト", "。"),
		("https://例え。テスト/x", "。次へ"),
		("https://a。b.example", "。然后"),
	] {
		for before in ["", "见。", "（"] {
			let text = format!("{before}{url}{after}");
			assert_eq!(spans(&text), [placed(&text, url)], "{text}");
		}
	}
	// Quotes and brackets around the URL and the sentence.
	assert_eq!(along("(https://example.com。然后) a/b"), [
		None,
		Some("https://example.com".to_owned()),
		None
	]);
}

#[test]
fn urls_next_to_each_other_are_separate_on_every_cell() {
	for (first, between, second) in [
		("ftp://a", "｡", "ftp://b.example"),
		("ftp://a", "。", "ftp://b.example"),
		("ftp://a", "，", "ftp://b.example"),
		("ftp://a", "。然后", "ftp://b.example"),
		("https://a.example", "。", "https://b.example"),
		("https://a.example", "。然后", "https://b.example/x"),
		("https://example.com", "。文档在这里。", "https://docs.example.com/x"),
		("https://example.com", "。文档在这里。", "file:///tmp/a.txt"),
		("https://example.com", "。文档。在这里。见", "https://docs.example.com/x"),
		("https://example.com。例え。jp", "。文档。", "https://docs.example.com/x"),
		("https://a。example", "。", "https://b。example/x"),
		("https://例え。テスト", "。", "https://b.example"),
		("https://例え。テスト", "。", "file:///tmp/a。b"),
	] {
		let text = format!("{first}{between}{second}");
		assert_eq!(spans(&text), [placed(&text, first), placed(&text, second)], "{text}");
	}
	assert_eq!(spans("www.a.example。www.b.example/x"), [
		("http://www.a.example".to_owned(), 0, 12),
		("http://www.b.example/x".to_owned(), 15, 29)
	]);
	assert_eq!(spans("www.a.example。文档。www.b.example/x"), [
		("http://www.a.example".to_owned(), 0, 12),
		("http://www.b.example/x".to_owned(), 21, 35)
	]);
	assert_eq!(spans("www.a.example。文档。https://b.example/x"), [
		("http://www.a.example".to_owned(), 0, 12),
		("https://b.example/x".to_owned(), 21, 39)
	]);
}

/// Without a scheme no host holds such a mark, as before; the part before
/// it alone would be another host.
#[test]
fn a_host_without_a_scheme_is_not_cut_at_a_label_separator() {
	for text in [
		"www.example.com。example.net/docs",
		"www.example.com。例え/docs",
		"www.例え。jp/x",
		"www.a.例え。テスト",
	] {
		assert_eq!(spans(text), [], "{text}");
	}
	for (text, url, start, end) in [
		("www.example.com。然后", "http://www.example.com", 0, 14),
		("www.example.com/a。example.net", "http://www.example.com/a", 0, 16),
		("见。www.example.com。", "http://www.example.com", 4, 18),
		("localhost:3000。然后", "http://localhost:3000", 0, 13),
		("localhost:3000。x.example", "http://localhost:3000", 0, 13),
		("localhost:3000。Then", "http://localhost:3000", 0, 13),
		("127.0.0.1:80/a。b/c", "http://127.0.0.1:80/a", 0, 13),
	] {
		assert_eq!(spans(text), [(url.to_owned(), start, end)], "{text}");
	}
}

#[test]
fn a_host_wrapped_at_a_label_separator_is_not_cut() {
	let url = "https://example.com。example.net/docs";
	// The mark in the first row's last columns, at the second's start, and
	// inside each row.
	for (cols, pad) in [(21, 0), (19, 0), (15, 0), (25, 0), (40, 19), (40, 21)] {
		let mut screen = Screen::new(cols, 4);
		screen.feed(format!("{}{url} ok", " ".repeat(pad)).as_bytes());
		for col in u16::try_from(pad).expect("a short row")..cols {
			let found = screen.url_at(0, col).map(|u| u.url);
			assert_eq!(found.as_deref(), Some(url), "{cols} columns, {pad} before, at {col}");
		}
	}
	for (cols, text) in [(21, "https://example.com。然后"), (19, "https://example.com。然后")]
	{
		let mut screen = Screen::new(cols, 3);
		screen.feed(text.as_bytes());
		for col in 0..19 {
			let found = screen.url_at(0, col).map(|u| u.url);
			assert_eq!(found.as_deref(), Some("https://example.com"), "{cols} columns, at {col}");
		}
	}
	// Nor is the rest of the host a URL of its own on the second row.
	let mut screen = Screen::new(21, 3);
	screen.feed("https://example.com。www.example.net/x".as_bytes());
	assert_eq!(screen.url_at(1, 3), None);
	// A wide mark that does not fit leaves the row's last column empty.
	for (text, expected) in [
		("https://example.com。example.net/docs", None),
		("https://example.com。然后", Some("https://example.com")),
		("https://example.com然后", Some("https://example.com")),
	] {
		let mut screen = Screen::new(20, 4);
		screen.feed(text.as_bytes());
		for col in 0..19 {
			assert_eq!(screen.url_at(0, col).map(|u| u.url).as_deref(), expected, "{text} at {col}");
		}
	}
}
