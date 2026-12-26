//! URLs under a cell: OSC 8 hyperlinks and plain-text URLs spanning wrapped
//! rows.
//!
//! A URL is one of the configured schemes followed by `://` and URL
//! characters. The
//! scan may continue onto the following rows — wrapped rows always, hard line
//! breaks unless `url_excluded_characters` contains a newline, which is how
//! mail clients' hard-wrapped URLs stay clickable — and the line breaks are
//! not part of the returned text. Trailing punctuation that cannot be part of
//! a URL is trimmed (`http://moo.com.` gives `http://moo.com`), and a URL
//! wrapped in brackets stops at the matching closing one. Chinese and Japanese
//! sentence marks and brackets end a URL wherever they stand ([`ends_link`]),
//! as those scripts put no space after them. `。`, `．` and `｡` also separate
//! the labels of a host (UTS 46), so there the text around one tells whether
//! the host goes on ([`joins_host`]). A `file://` URL keeps them all: a file's
//! name may hold one.
//!
//! Beyond kitty, two shapes written without a scheme are URLs too, opened as
//! `http://`: a `www.` host at a word start (as chat markdown links it) and
//! `localhost` or `127.0.0.1` followed by a port.

use super::{
	Screen,
	selection::{Point, Selection, SelectionMode},
};
use crate::cell::{Cell, Width};

/// The shortest run of characters a URL needs, and the shortest row that can
/// hold one.
const MIN_URL_LEN: usize = 5;

/// How many rows a URL may be continued onto.
const MAX_WRAPPED_ROWS: usize = 20;

/// The scheme a URL written without one opens with.
const BARE_SCHEME: &str = "http://";

/// What a URL starts with that keeps the marks of [`ends_link`].
const FILE_SCHEME: &str = "file://";

/// What a URL written without a scheme starts with, at a word start: a
/// `www.` host, or a local host and the `:` of its port.
const BARE_PREFIXES: [&str; 3] = ["www.", "localhost:", "127.0.0.1:"];

/// The URL under a cell ([`Screen::url_at`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellUrl {
	/// The URL.
	pub url:       String,
	/// It came from an OSC 8 hyperlink, whose text need not show where it
	/// goes (kitty's `allow_hyperlinks ask` confirms these); else it was
	/// detected in the cells' text.
	pub hyperlink: bool,
}

/// One row a URL scan reads: the stored cells (a history row keeps no trailing
/// blanks) plus the grid width, so a column past the stored cells reads as an
/// erased cell, as kitty's fixed-width lines do.
#[derive(Clone, Copy)]
struct Row<'a> {
	/// The row's cells.
	cells:   &'a [Cell],
	/// Grid columns.
	cols:    usize,
	/// Whether the row's text continues on the next one.
	wrapped: bool,
	/// The range row.
	y:       i64,
	/// The marks of [`ends_link`] before this row and column are the URL's;
	/// from there on they end it.
	marks:   (i64, usize),
}

/// [`Row::marks`] of a URL that keeps none.
const NO_MARKS: (i64, usize) = (i64::MIN, 0);

/// [`Row::marks`] of a URL that keeps them all.
const ALL_MARKS: (i64, usize) = (i64::MAX, 0);

/// A character of a URL as [`Screen::host_chars`] reads it.
struct HostChar {
	/// The character.
	ch:     char,
	/// The range row and column after it.
	next:   (i64, usize),
	/// An empty column is before it: a wide character did not fit at the end
	/// of the row above.
	padded: bool,
}

impl Row<'_> {
	/// The character at `col`; an erased cell past the stored ones, a blank
	/// for a mark that ends a URL.
	fn ch(&self, col: usize) -> char {
		if self.is_end(col) {
			' '
		} else {
			self.stored(col)
		}
	}

	/// The character stored at `col`.
	fn stored(&self, col: usize) -> char {
		self.cells.get(col).map_or_default(|cell| cell.ch())
	}

	/// Whether `col` holds a mark that ends a URL.
	fn is_end(&self, col: usize) -> bool {
		(self.y, col) >= self.marks && ends_link(self.stored(col))
	}

	/// Whether `col` is the second column of a wide character.
	fn is_spacer(&self, col: usize) -> bool {
		self
			.cells
			.get(col)
			.is_some_and(|cell| cell.width() == Width::Spacer)
	}

	/// The column after the character at `col` (a wide character's second
	/// column is not a character of its own).
	fn next(&self, col: usize) -> usize {
		if self
			.cells
			.get(col)
			.is_some_and(|cell| cell.width() == Width::Wide)
			&& self.is_spacer(col + 1)
		{
			col + 2
		} else {
			col + 1
		}
	}

	/// The column of the character before `col`, or `cols` when there is none.
	fn prev(&self, col: usize) -> usize {
		if col == 0 {
			return self.cols;
		}
		let mut col = col - 1;
		if col > 0 && self.is_spacer(col) {
			col -= 1;
		}
		col
	}

	/// The column of the `n`-th character before `col`, or `cols` past the
	/// row's start.
	fn prev_nth(&self, col: usize, n: usize) -> usize {
		let mut col = col;
		for _ in 0..n {
			col = self.prev(col);
			if col >= self.cols {
				return self.cols;
			}
		}
		col
	}

	/// The column of the first character at or after `from` equal to `ch`, or
	/// `cols` when there is none.
	fn find(&self, from: usize, ch: char) -> usize {
		let mut col = from;
		while col < self.cols {
			if self.ch(col) == ch {
				return col;
			}
			col = self.next(col);
		}
		self.cols
	}
}

/// Where a URL scan ended: its first and last column and the last row it
/// reaches.
struct UrlSpan {
	/// Column the URL starts at on the first row.
	start:  usize,
	/// Column the URL ends at (inclusive) on the last row.
	end:    usize,
	/// Range row the URL ends on.
	last_y: i64,
}

impl Screen {
	/// The URL under the visible cell (row, column): the URL of the OSC 8
	/// hyperlink the cell carries, else the plain-text URL detected around it.
	/// `None` when the cell holds no URL.
	///
	/// URLs are detected whether or not `detect_urls` is set — kitty keeps
	/// them clickable — so an embedder that only wants to highlight them when
	/// configured checks [`detect_urls`](Self::detect_urls).
	#[must_use]
	pub fn url_at(&self, row: u16, col: u16) -> Option<CellUrl> {
		if usize::from(row) >= self.rows {
			return None;
		}
		self.url_at_range(self.range_row(usize::from(row)), col)
	}

	/// Range-row counterpart of [`Screen::url_at`].
	#[must_use]
	pub fn url_at_range(&self, row: i64, col: u16) -> Option<CellUrl> {
		let mut x = usize::from(col);
		let min = if self.alt_screen() {
			0
		} else {
			-(self.scroll.history.len() as i64)
		};
		let max = (self.rows as i64).saturating_sub(1);
		if row < min || row > max || x >= self.cols {
			return None;
		}
		let cells = &self.line_at_range(row)?.cells();
		if x > 0
			&& cells
				.get(x)
				.is_some_and(|cell| cell.width() == Width::Spacer)
		{
			x -= 1;
		}
		let link = cells.get(x).map_or_default(|cell| cell.link());
		if link != 0
			&& let Some(url) = self.hyperlink(link)
		{
			return Some(CellUrl { url: url.to_owned(), hyperlink: true });
		}
		let (selection, bare) = self.url_selection_at(row, x)?;
		let text = self.text_for_range(selection, false, false).concat();
		let url = if bare {
			format!("{BARE_SCHEME}{text}")
		} else {
			text
		};
		Some(CellUrl { url, hyperlink: false })
	}

	/// The URL the selection is, when its text is exactly one: whitespace
	/// around it and the trailing punctuation a detected URL loses aside, a
	/// configured scheme, `://` and URL characters, or a URL written without
	/// a scheme (given `http://`). The marks of [`ends_link`] inside it stay:
	/// the selection tells where the URL ends. Rows count as one URL only
	/// where the terminal wrapped them; a rectangle selection is never one.
	#[must_use]
	pub fn selection_url(&self) -> Option<String> {
		let selection = self.selection.range().filter(|s| !s.rectangle)?;
		self.url_of(&self.text_for_range(selection, true, false).concat())
	}

	/// The URL `text` is, by the rules of
	/// [`selection_url`](Self::selection_url): for text selected outside the
	/// cells.
	#[must_use]
	pub fn url_of(&self, text: &str) -> Option<String> {
		let text = text.trim().trim_end_matches(Self::can_strip_from_url_end);
		if text.is_empty()
			|| !text
				.chars()
				.all(|ch| !ch.is_whitespace() && self.hostname_char(ch))
		{
			return None;
		}
		if let Some((scheme, rest)) = text.split_once("://") {
			return (!rest.is_empty() && self.config.url_prefixes.iter().any(|p| p == scheme))
				.then(|| text.to_owned());
		}
		is_bare_url(text).then(|| format!("{BARE_SCHEME}{text}"))
	}

	/// The first and last cell of the plain-text URL containing `p`, for a
	/// word selection to take whole; `None` off a URL or outside the
	/// kept lines.
	pub(super) fn url_range_at(&self, p: Point) -> Option<(Point, Point)> {
		let y = p.line.wrapping_sub(self.scroll.pushed).cast_signed();
		let min = if self.alt_screen() {
			0
		} else {
			-(self.scroll.history.len() as i64)
		};
		let max = (self.rows as i64).saturating_sub(1);
		if y < min || y > max {
			return None;
		}
		let (selection, _) = self.url_selection_at(y, p.col)?;
		Some((selection.start, selection.end))
	}

	/// The cells of the plain-text URL containing range cell (`y`, `x`),
	/// and whether it is written without a scheme.
	fn url_selection_at(&self, y: i64, x: usize) -> Option<(Selection, bool)> {
		let x = if x > 0 && self.row(y)?.is_spacer(x) {
			x - 1
		} else {
			x
		};
		let select = |span: UrlSpan| {
			let start = Point { line: self.abs_of_range(y), col: span.start };
			Selection {
				start,
				end: Point { line: self.abs_of_range(span.last_y), col: span.end },
				anchor: start,
				mode: SelectionMode::Char,
				rectangle: false,
			}
		};
		if let Some(span) = self.detect_url(y, x) {
			return Some((select(span), false));
		}
		let selection = select(self.detect_bare_url(y, x)?);
		is_bare_url(&self.text_for_range(selection, false, false).concat())
			.then_some((selection, true))
	}

	/// Whether URLs are detected under the mouse (`detect_urls`).
	#[must_use]
	pub const fn detect_urls(&self) -> bool {
		self.config.detect_urls
	}

	/// One range row of the scan (see [`Row`]).
	fn row(&self, y: i64) -> Option<Row<'_>> {
		if self.alt_screen() && y < 0 {
			return None;
		}
		let line = self.line_at_range(y)?;
		Some(Row { cells: line.cells(), cols: self.cols, wrapped: line.wrapped, y, marks: NO_MARKS })
	}

	/// The row below `row`, for the same URL.
	fn row_below(&self, row: &Row<'_>) -> Option<Row<'_>> {
		Some(Row { marks: row.marks, ..self.row(row.y + 1)? })
	}

	/// Whether `ch` may not appear in a URL (`url_excluded_characters`).
	fn url_excluded(&self, ch: char) -> bool {
		self.config.url_excluded_characters.contains(ch)
	}

	/// Whether `ch` is legal in a URL, whatwg's URL code points.
	fn url_legal(ch: char) -> bool {
		if (ch as u32) < 0xa0 {
			return matches!(
				ch,
				'!' | '$'
					| '&'
					| '\''
					| '/'
					| ':'
					| ';'
					| '@'
					| '_'
					| '~'
					| '('
					| ')'
					| '*'
					| '+'
					| ','
					| '-'
					| '.'
					| '='
					| '?'
					| '%'
					| '#'
			) || ch.is_ascii_alphanumeric();
		}
		let cp = ch as u32;
		// Surrogates, code points outside Unicode and noncharacters are
		// rejected; everything else is legal.
		!(cp > 0x10_fffd
			|| (0xd800..=0xdfff).contains(&cp)
			|| (0xfdd0..=0xfdef).contains(&cp)
			|| cp & 0xffff >= 0xfffe)
	}

	/// Whether `ch` may appear in a URL.
	fn url_char(&self, ch: char) -> bool {
		Self::url_legal(ch) && !self.url_excluded(ch)
	}

	/// Whether `ch` may appear in the hostname part of a URL (IPv6 literals
	/// keep their brackets).
	fn hostname_char(&self, ch: char) -> bool {
		ch == '[' || ch == ']' || self.url_char(ch)
	}

	/// Whether trailing `ch` is punctuation to trim from a detected URL.
	/// Unicode punctuation is approximated by the ASCII punctuation class
	/// plus the punctuation blocks; the characters that are meaningful at the
	/// end of a URL are kept.
	const fn can_strip_from_url_end(ch: char) -> bool {
		is_punctuation(ch) && !matches!(ch, '/' | '&' | '-' | ')' | ']' | '}' | '*')
	}

	/// The URL containing the cell at (`y`, `x`), scanned row by row.
	fn detect_url(&self, y: i64, x: usize) -> Option<UrlSpan> {
		let mut row = Row { marks: ALL_MARKS, ..self.row(y)? };
		let mut start = self.url_start_at(&row, x);
		let file = Self::row_has_text_at(&row, start, FILE_SCHEME);
		if !file {
			row.marks = NO_MARKS;
			start = self.url_start_at(&row, x);
		}
		if start >= row.cols {
			return None;
		}
		let sentinel = Self::url_sentinel(&row, start);
		if !file {
			let host = (0..3).fold(row.find(start, ':'), |at, _| row.next(at));
			row.marks = self.host_marks(&row, host, sentinel, false)?;
			// The scheme found may be of a URL that ended before `x`.
			if (start..=x).any(|col| row.is_end(col)) {
				return None;
			}
		}
		let next_starts = self
			.row_below(&row)
			.is_some_and(|next| self.row_starts_with_url_chars(&next, true));
		let last_hostname = Self::last_hostname_char_pos(&row, start);
		let end =
			self.url_end_at(&row, x, true, sentinel, next_starts, x <= last_hostname, last_hostname);
		if end <= start {
			return None;
		}
		Some(self.extend_url(&row, start, end, sentinel, last_hostname))
	}

	/// The run of URL characters containing the cell at (`y`, `x`) from where
	/// it starts like a URL written without a scheme ([`BARE_PREFIXES`]); the
	/// caller checks what it holds ([`is_bare_url`]).
	fn detect_bare_url(&self, y: i64, x: usize) -> Option<UrlSpan> {
		let row = self.row(y)?;
		if x >= row.cols || row.cols <= MIN_URL_LEN + 3 {
			return None;
		}
		let start = self.bare_url_start_at(y, &row, x)?;
		// After a label separator that is another URL's, it is of that host.
		let before = if start > 0 {
			Some(row)
		} else {
			self.row(y - 1).filter(|above| above.wrapped)
		};
		if let Some(before) = before {
			let col = before.prev(if start > 0 { start } else { before.cols });
			if separates_labels(before.stored(col)) && self.detect_url(before.y, col).is_some() {
				return None;
			}
		}
		let sentinel = Self::url_sentinel(&row, start);
		if sentinel != '\0' && (start..=x).any(|col| row.ch(col) == sentinel) {
			return None;
		}
		if self.host_marks(&row, start, sentinel, true)? != NO_MARKS {
			return None;
		}
		let next_starts = self
			.row(y + 1)
			.is_some_and(|next| self.row_starts_with_url_chars(&next, false));
		// No hostname column: an IPv6 literal's brackets need a scheme.
		let end = self.url_end_at(&row, x, true, sentinel, next_starts, false, 0);
		if end < x {
			return None;
		}
		Some(self.extend_url(&row, start, end, sentinel, 0))
	}

	/// The column a URL written without a scheme and containing `x` starts
	/// at: the first word start in the URL characters up to `x` that one of
	/// [`BARE_PREFIXES`] follows.
	fn bare_url_start_at(&self, y: i64, row: &Row<'_>, x: usize) -> Option<usize> {
		if !self.url_char(row.ch(x)) {
			return None;
		}
		let mut run = x;
		loop {
			let prev = row.prev(run);
			if prev >= row.cols || !self.url_char(row.ch(prev)) {
				break;
			}
			run = prev;
		}
		let mut col = run;
		while col <= x {
			let before = if col > 0 {
				row.ch(row.prev(col))
			} else {
				// The end of the row this one continues.
				self
					.row(y - 1)
					.filter(|above| above.wrapped)
					.map_or('\0', |above| above.ch(above.prev(above.cols)))
			};
			if starts_word(before)
				&& BARE_PREFIXES
					.iter()
					.any(|prefix| Self::row_has_text_at(row, col, prefix))
			{
				return Some(col);
			}
			col = row.next(col);
		}
		None
	}

	/// The characters of the URL of `row` from `col` on, over the rows it
	/// wraps onto, up to one no URL holds, `sentinel`, or a mark that is no
	/// label separator.
	fn host_chars<'a>(
		&'a self,
		row: &Row<'a>,
		col: usize,
		sentinel: char,
	) -> impl Iterator<Item = HostChar> + 'a {
		let last_y = row.y + MAX_WRAPPED_ROWS as i64;
		let (mut row, mut col) = (*row, col);
		std::iter::from_fn(move || {
			let mut padded = false;
			if col + 1 == row.cols && row.wrapped && row.stored(col) == '\0' {
				padded = true;
				col += 1;
			}
			if col >= row.cols {
				if row.y >= last_y || (self.url_excluded('\n') && !row.wrapped) {
					return None;
				}
				row = self.row_below(&row)?;
				col = 0;
			}
			let ch = row.stored(col);
			if ch == sentinel || !self.hostname_char(ch) || (ends_link(ch) && !separates_labels(ch)) {
				return None;
			}
			col = row.next(col);
			Some(HostChar { ch, next: (row.y, col), padded })
		})
	}

	/// The [`Row::marks`] of the URL of `row` whose host is at `host`: up to
	/// the last label separator of its host. `None` when the host cannot be
	/// followed over a row's end, as a part of it is another host. `bare`: the
	/// URL is written without a scheme.
	fn host_marks(
		&self,
		row: &Row<'_>,
		host: usize,
		sentinel: char,
		bare: bool,
	) -> Option<(i64, usize)> {
		if !self
			.host_chars(row, host, sentinel)
			.take_while(|c| !ends_authority(c.ch))
			.any(|c| separates_labels(c.ch))
		{
			return Some(NO_MARKS);
		}
		let chars: Vec<HostChar> = self.host_chars(row, host, sentinel).collect();
		let text: Vec<char> = chars.iter().map(|c| c.ch).collect();
		let mut marks = NO_MARKS;
		let mut end = 0;
		while end < text.len() && !ends_authority(text[end]) {
			if separates_labels(text[end]) {
				if !joins_host(&text[..end], &text[end + 1..], bare) {
					break;
				}
				marks = chars[end].next;
			}
			end += 1;
		}
		(marks == NO_MARKS || !chars[..end].iter().any(|c| c.padded)).then_some(marks)
	}

	/// Whether the row's characters from `col` on spell `text`.
	fn row_has_text_at(row: &Row<'_>, col: usize, text: &str) -> bool {
		let mut col = col;
		text.chars().all(|expected| {
			let matched = col < row.cols && row.ch(col) == expected;
			col = row.next(col);
			matched
		})
	}

	/// The column a URL containing `x` starts at, or `cols` when `x` is not in
	/// one.
	fn url_start_at(&self, row: &Row<'_>, x: usize) -> usize {
		if x >= row.cols || row.cols <= MIN_URL_LEN + 3 {
			return row.cols;
		}
		let max_prefix_len = self
			.config
			.url_prefixes
			.iter()
			.map(|prefix| prefix.chars().count())
			.max()
			.unwrap_or(0);
		// First a "://" just after the cursor, then one anywhere before it. A
		// short URL's end may lie between the cursor and where this starts, so
		// without a URL around `x` it starts over from each mark on the way.
		let mut from = (x + max_prefix_len + 3).min(row.cols - 1);
		if row.is_spacer(from) && (x..row.cols).any(|col| row.is_end(col)) {
			from = row.prev(from + 1);
		}
		loop {
			let ahead = self.find_colon_slash(row, from, x.saturating_sub(2));
			if ahead != 0
				&& self.has_url_beyond_colon_slash(row, ahead)
				&& let Some(start) = self.url_prefix_at(row, ahead)
				&& start <= x
			{
				return start;
			}
			let Some(mark) = (x + 1..from).rev().find(|&col| row.is_end(col)) else {
				break;
			};
			from = mark;
		}
		let colon = self.find_colon_slash(row, x, 0);
		if colon == 0
			|| row.cols < colon + MIN_URL_LEN + 3
			|| !self.has_url_beyond_colon_slash(row, colon)
		{
			return row.cols;
		}
		self.url_prefix_at(row, colon).unwrap_or(row.cols)
	}

	/// The column of the `:` of the `://` at or before `x`, or 0 when there is
	/// none; every character walked over must be a hostname character or a mark
	/// that ends a URL.
	fn find_colon_slash(&self, row: &Row<'_>, x: usize, limit: usize) -> usize {
		#[derive(Clone, Copy, PartialEq, Eq)]
		enum State {
			Any,
			FirstSlash,
			SecondSlash,
		}
		let limit = limit.max(2);
		let mut pos = x.min(row.cols.saturating_sub(1));
		if pos < limit {
			return 0;
		}
		let nth = |n: usize| (0..n).fold(pos, |at, _| row.next(at));
		let mut state = if row.ch(pos) == ':' && row.ch(nth(1)) == '/' && row.ch(nth(2)) == '/' {
			State::SecondSlash
		} else if row.ch(pos) == '/' && row.ch(nth(1)) == '/' {
			State::FirstSlash
		} else {
			State::Any
		};
		loop {
			if !(self.hostname_char(row.ch(pos)) || row.is_end(pos)) {
				return 0;
			}
			state = match state {
				State::Any if row.ch(pos) == '/' => State::FirstSlash,
				State::FirstSlash if row.ch(pos) == '/' => State::SecondSlash,
				State::SecondSlash if row.ch(pos) == ':' => return pos,
				State::SecondSlash if row.ch(pos) == '/' => State::SecondSlash,
				_ => State::Any,
			};
			let prev = row.prev(pos);
			if prev >= row.cols || prev < limit {
				return 0;
			}
			pos = prev;
		}
	}

	/// Whether enough URL follows the `:` at `pos` for the `://` to be one.
	fn has_url_beyond_colon_slash(&self, row: &Row<'_>, pos: usize) -> bool {
		let mut pos = pos;
		let mut slashes = 0;
		let mut count = 0;
		loop {
			pos = row.next(pos);
			if pos >= row.cols || count >= MIN_URL_LEN + 2 {
				return true;
			}
			count += 1;
			// A mark ends a URL shorter than the characters looked at, once
			// something follows its `//`.
			if row.is_end(pos) {
				return count > 3;
			}
			let ch = row.ch(pos);
			if slashes < 3 {
				if !self.hostname_char(ch) {
					return false;
				}
				if ch == '/' {
					slashes += 1;
				}
			} else if !self.url_char(ch) {
				return false;
			}
		}
	}

	/// The column a configured URL scheme starts at, ending just before `at`.
	fn url_prefix_at(&self, row: &Row<'_>, at: usize) -> Option<usize> {
		for prefix in &self.config.url_prefixes {
			let chars: Vec<char> = prefix.chars().collect();
			if at < chars.len() {
				continue;
			}
			let mut start = at;
			let mut matched = true;
			for &expected in chars.iter().rev() {
				start = row.prev(start);
				if start >= row.cols || row.ch(start) != expected {
					matched = false;
					break;
				}
			}
			if matched {
				return Some(start);
			}
		}
		None
	}

	/// The column just before the third `/` at or after `url_start` — the end
	/// of the hostname — or `cols` when the row holds no more.
	fn last_hostname_char_pos(row: &Row<'_>, url_start: usize) -> usize {
		let mut slashes = 0;
		let mut at = url_start;
		while at < row.cols {
			let pos = row.find(at, '/');
			if pos >= row.cols {
				return row.cols;
			}
			slashes += 1;
			if slashes > 2 {
				return row.prev(pos);
			}
			at = row.next(pos);
		}
		row.cols
	}

	/// The character just before the URL that opens a pair the URL must stop
	/// at, or `'\0'`.
	fn url_sentinel(row: &Row<'_>, url_start: usize) -> char {
		let before = if url_start > 0 && url_start < row.cols {
			row.ch(row.prev_nth(url_start, 1))
		} else {
			'\0'
		};
		match before {
			'"' | '\'' | '*' => before,
			'(' => ')',
			'[' => ']',
			'{' => '}',
			'<' => '>',
			_ => '\0',
		}
	}

	/// Whether the row starts with characters a URL could continue into.
	fn row_starts_with_url_chars(&self, row: &Row<'_>, in_hostname: bool) -> bool {
		let ch = row.ch(0);
		if in_hostname {
			self.hostname_char(ch)
		} else {
			self.url_char(ch)
		}
	}

	/// Whether the character at `col` belongs to the URL.
	fn url_pos_ok(
		&self,
		row: &Row<'_>,
		col: usize,
		in_hostname: bool,
		last_hostname_char_pos: usize,
	) -> bool {
		if col >= row.cols {
			return false;
		}
		let ch = row.ch(col);
		if in_hostname && col <= last_hostname_char_pos {
			self.hostname_char(ch)
		} else {
			self.url_char(ch)
		}
	}

	/// The column the URL containing `x` ends at, or 0 when `x` is not in one.
	fn url_end_at(
		&self,
		row: &Row<'_>,
		x: usize,
		check_short: bool,
		sentinel: char,
		next_row_starts_with_url_chars: bool,
		in_hostname: bool,
		last_hostname_char_pos: usize,
	) -> usize {
		let not_ok = |col: usize| {
			(sentinel != '\0' && row.ch(col) == sentinel)
				|| !self.url_pos_ok(row, col, in_hostname, last_hostname_char_pos)
		};
		if x >= row.cols || (check_short && row.cols <= MIN_URL_LEN + 3) || not_ok(x) {
			return 0;
		}
		let mut end = x;
		let mut next = row.next(end);
		while next < row.cols {
			if not_ok(next) {
				break;
			}
			end = next;
			next = row.next(end);
		}
		if row.next(end) < row.cols || !next_row_starts_with_url_chars {
			// Trailing punctuation is not part of the URL, unless the URL
			// continues on the next row.
			while end > x && Self::can_strip_from_url_end(row.ch(end)) {
				let prev = row.prev_nth(end, 1);
				if prev >= row.cols || prev < x {
					break;
				}
				end = prev;
			}
		}
		end
	}

	/// Follows the URL onto the rows below, returning where it ends. kitty
	/// looks two rows ahead when deciding whether to trim trailing punctuation;
	/// this uses the row the URL is actually continuing on, which only differs
	/// for a URL stopped by a blank row.
	fn extend_url(
		&self,
		row: &Row<'_>,
		start: usize,
		end: usize,
		sentinel: char,
		last_hostname_char_pos: usize,
	) -> UrlSpan {
		let newlines_allowed = !self.url_excluded('\n');
		let (mut row, mut y, mut x) = (*row, row.y, end);
		let mut last_hostname = last_hostname_char_pos;
		let orig_y = y;
		for _ in 0..MAX_WRAPPED_ROWS {
			let in_hostname = last_hostname >= row.cols;
			if row.next(x) < row.cols || (!newlines_allowed && !row.wrapped) {
				break;
			}
			let Some(next) = self.row_below(&row) else {
				break;
			};
			let mut next_starts = self.row_starts_with_url_chars(&next, in_hostname);
			if next_starts && !next.wrapped && !newlines_allowed {
				next_starts = false;
			}
			if sentinel != '\0' && next_starts && next.ch(0) == sentinel {
				next_starts = false;
			}
			if in_hostname {
				let pos = next.find(0, '/');
				last_hostname = if pos < next.cols {
					next.prev_nth(pos, 1)
				} else {
					next.cols
				};
			}
			let next_in_hostname = last_hostname >= next.cols;
			let new_x = self.url_end_at(
				&next,
				0,
				false,
				sentinel,
				next_starts,
				next_in_hostname,
				last_hostname,
			);
			if new_x == 0 && !self.row_starts_with_url_chars(&next, next_in_hostname) {
				break;
			}
			y += 1;
			x = new_x;
			row = next;
		}
		if sentinel != '\0' && x == 0 && y > orig_y {
			// The URL reached the closing bracket at the start of a new row:
			// end it at the previous row instead.
			if let Some(row) = self.row(y)
				&& row.ch(0) == sentinel
			{
				y -= 1;
				x = row.cols - 1;
				if row.is_spacer(x) && x > 0 {
					x -= 1;
				}
			}
		}
		UrlSpan { start, end: x, last_y: y }
	}
}

/// Whether a URL written without a scheme may start after `before`: not
/// inside a word, a host name, an address or a path.
fn starts_word(before: char) -> bool {
	!before.is_alphanumeric()
		&& !matches!(
			before,
			'.' | '-' | '_' | '@' | '/' | ':' | '\\' | '%' | '#' | '?' | '&' | '+' | '~'
		)
}

/// Whether `text` is a URL written without its scheme: a `www.` host of at
/// least three labels (`www.conf` is a file), or `localhost` or `127.0.0.1`
/// with a port; a path, query or fragment may follow either.
fn is_bare_url(text: &str) -> bool {
	let authority = &text[..text.find(['/', '?', '#']).unwrap_or(text.len())];
	let is_port =
		|port: &str| (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit());
	let Some(rest) = authority.strip_prefix("www.") else {
		return BARE_PREFIXES
			.iter()
			.any(|prefix| authority.strip_prefix(prefix).is_some_and(is_port));
	};
	let (host, port) = match rest.split_once(':') {
		Some((host, port)) => (host, Some(port)),
		None => (rest, None),
	};
	host.contains('.')
		&& host.split('.').all(|label| {
			!label.is_empty() && label.chars().all(|ch| ch.is_alphanumeric() || ch == '-')
		})
		&& port.is_none_or(is_port)
}

/// Whether `ch` ends the authority of a URL, its host and what is written with
/// it.
const fn ends_authority(ch: char) -> bool {
	matches!(ch, '/' | '?' | '#')
}

/// Whether `ch` is a mark that separates the labels of a host as `.` does
/// (UTS 46).
const fn separates_labels(ch: char) -> bool {
	matches!(ch, '。' | '．' | '｡')
}

/// Whether a label separator ([`separates_labels`]) in a URL's authority, with
/// `before` and `after` around it, is part of the host rather than the end of
/// a sentence. Where both can be, it is: a part of a host is another host.
/// `bare`: the URL is written without a scheme, and so may the next one be.
fn joins_host(before: &[char], after: &[char], bare: bool) -> bool {
	let label = after
		.iter()
		.position(|&ch| ends_authority(ch) || separates_labels(ch))
		.unwrap_or(after.len());
	// Another URL starts in the text after it.
	if after[..label].ends_with(&[':']) && after[label..].starts_with(&['/', '/'])
		|| bare
			&& BARE_PREFIXES
				.iter()
				.any(|prefix| after.iter().copied().take(prefix.len()).eq(prefix.chars()))
	{
		return false;
	}
	let end = after
		.iter()
		.position(|&ch| ends_authority(ch))
		.unwrap_or(after.len());
	let (rest, tail) = after.split_at(end);
	if rest.contains(&'@') {
		return true;
	}
	let host = &before[before
		.iter()
		.rposition(|&ch| ch == '@')
		.map_or(0, |at| at + 1)..];
	// Nothing of a host follows its port; an IPv6 literal has one too, or `:`s.
	if host.contains(&':') {
		return false;
	}
	match after[..label] {
		[] => return false,
		[first, ..] if first.is_ascii_alphanumeric() => return true,
		['_' | '-' | '%', second, ..] if second.is_ascii_alphanumeric() => return true,
		[first, ..] if first.is_ascii() => return false,
		_ => {},
	}
	// Words, or a label in another script: a path, query, port or ASCII label
	// after it, or no whole host before it, tells a host.
	let port = rest
		.array_windows()
		.any(|&[ch, next]| ch == ':' && next.is_ascii_digit());
	let goes_on = match tail {
		['/', '/', ..] => !rest.ends_with(&[':']),
		['/', ..] | [_, _, ..] => true,
		_ => false,
	};
	let ascii_label = rest
		.array_windows()
		.any(|&[ch, next]| (ch == '.' || separates_labels(ch)) && next.is_ascii_alphabetic());
	port || goes_on || ascii_label || !is_whole_host(host)
}

/// Whether `host` reads as a whole host name: `localhost`, or labels of which
/// the last is ASCII, as most top-level domains are.
fn is_whole_host(host: &[char]) -> bool {
	let separates = |ch: char| ch == '.' || separates_labels(ch);
	match host.iter().rposition(|&ch| separates(ch)) {
		Some(at) => at > 0 && at + 1 < host.len() && host[at + 1..].iter().all(char::is_ascii),
		None => host.iter().copied().eq("localhost".chars()),
	}
}

/// Whether `ch` ends a link or a file path written in text: a Chinese or
/// Japanese sentence mark or bracket, which stands against the words around it
/// without a space, or the full-width space.
///
/// These are the characters of the CJK Symbols and Punctuation and Halfwidth
/// and Fullwidth Forms blocks that Unicode classes as terminal punctuation or
/// as an opening or closing bracket, and the double quotes Chinese text uses.
/// Marks that names hold stay out: the middle dot, the wave dash, the
/// iteration marks, `’` (an apostrophe) and full-width symbols such as `／`.
#[must_use]
pub const fn ends_link(ch: char) -> bool {
	matches!(
		ch,
		'“' | '”'
			| '\u{3000}'..='。'
			| '〈'..='】'
			| '〔'..='〛'
			| '〝'..='〟'
			| '！' | '（'
			| '）' | '，'
			| '．' | '：'
			| '；' | '？'
			| '［' | '］'
			| '｛' | '｝'
			| '｟'..='､'
	)
}

/// Whether `ch` is punctuation, Unicode general category `P*`, which is
/// trimmed from the end of a detected URL.
///
/// The ASCII punctuation class is exact; for other scripts the common
/// punctuation blocks are covered, which is what appears in practice (CJK
/// quotes and commas, fullwidth punctuation, general punctuation).
const fn is_punctuation(ch: char) -> bool {
	let cp = ch as u32;
	if cp < 0x80 {
		return matches!(
			ch,
			'!' | '"'
				| '#'
				| '%'
				| '&'
				| '\''
				| '('
				| ')'
				| '*'
				| ','
				| '-'
				| '.'
				| '/'
				| ':'
				| ';'
				| '?'
				| '@'
				| '['
				| '\\'
				| ']'
				| '_'
				| '{'
				| '}'
		);
	}
	matches!(cp,
		0xa1 | 0xa7 | 0xab | 0xb6 | 0xb7 | 0xbb | 0xbf
		| 0x2010..=0x2027 | 0x2030..=0x205e
		| 0x2e00..=0x2e4f
		| 0x3001..=0x3003 | 0x3008..=0x3011 | 0x3014..=0x301f | 0x3030 | 0x303d
		| 0xfe10..=0xfe19 | 0xfe30..=0xfe52 | 0xfe54..=0xfe61 | 0xfe63 | 0xfe68 | 0xfe6a..=0xfe6b
		| 0xff01..=0xff03 | 0xff05..=0xff0a | 0xff0c..=0xff0f | 0xff1a..=0xff1b | 0xff1f..=0xff20
		| 0xff3b..=0xff3d | 0xff3f | 0xff5b | 0xff5d | 0xff5f..=0xff65)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::config::Config;

	/// A 30×3 screen holding `display` drawn at column `col`, and the URL found
	/// at column `at` of row 0.
	fn detect(display: &str, col: u16, at: u16) -> Option<String> {
		let mut screen = Screen::new(30, 3);
		screen.feed(format!("\x1b[1;{}H{display}", col + 1).as_bytes());
		screen.url_at(0, at).map(|found| found.url)
	}

	/// [`detect`] with the URL starting at the screen's left edge, checked one
	/// cell inside it.
	fn detect_here(display: &str, expected: &str) {
		assert_eq!(detect(display, 0, 1).as_deref(), Some(expected), "display: {display}");
	}

	#[test]
	fn detects_a_url_under_the_cursor() {
		detect_here("http://moo.com", "http://moo.com");
		detect_here("http://moo.com/something?else=+&what-", "http://moo.com/something?else=+&what-");
		detect_here("http://moo.com#fragme", "http://moo.com#fragme");
		detect_here("https://t.me/#1_*_*_*_*", "https://t.me/#1_*_*_*_*");
		// A URL after other text.
		assert_eq!(detect("see http://moo.com now", 0, 6).as_deref(), Some("http://moo.com"));
		// Nothing when there is no URL.
		assert_eq!(detect("just text", 0, 2), None);
	}

	#[test]
	fn www_hosts_and_local_ports_link_without_a_scheme() {
		detect_here("www.example.com.", "http://www.example.com");
		assert_eq!(
			detect("see www.example.com/a?b=1, ok", 0, 6).as_deref(),
			Some("http://www.example.com/a?b=1")
		);
		assert_eq!(detect("(www.example.com)", 0, 2).as_deref(), Some("http://www.example.com"));
		detect_here("localhost:3000/x", "http://localhost:3000/x");
		assert_eq!(detect("at 127.0.0.1:8080.", 0, 5).as_deref(), Some("http://127.0.0.1:8080"));
		// A scheme keeps the URL as written.
		detect_here("https://www.example.com", "https://www.example.com");
		// No port, no link; nor a file named like a host, nor inside a word.
		for display in [
			"localhost",
			"localhost: ok",
			"localhost:http",
			"127.0.0.1",
			"www.conf",
			"a.www.example.com",
			"me@localhost:22",
		] {
			let at = u16::try_from(display.len() - 1).expect("a short row");
			for col in [1, at] {
				assert_eq!(detect(display, 0, col), None, "display: {display} at {col}");
			}
		}
	}

	#[test]
	fn a_word_selection_takes_the_whole_url() {
		let mut screen = Screen::new(40, 2);
		screen.feed(b"open http://localhost:3000/a?b=1 now\r\nsrc/main.rs:12 localhost:8080");
		screen.select_word((0, 14));
		assert_eq!(screen.selection_text().as_deref(), Some("http://localhost:3000/a?b=1"));
		// On the port's colon too, which is no word character.
		screen.select_word((0, 21));
		assert_eq!(screen.selection_text().as_deref(), Some("http://localhost:3000/a?b=1"));
		screen.select_word((1, 16));
		assert_eq!(screen.selection_text().as_deref(), Some("localhost:8080"));
		// A path and its line stay two words.
		screen.select_word((1, 2));
		assert_eq!(screen.selection_text().as_deref(), Some("src/main.rs"));
		// A word drag from the URL keeps it whole.
		screen.select_word((0, 14));
		screen.extend_selection((0, 34), SelectionMode::Word);
		assert_eq!(screen.selection_text().as_deref(), Some("http://localhost:3000/a?b=1 now"));
	}

	#[test]
	fn a_selection_that_is_one_url_reads_as_it() {
		let mut screen = Screen::new(30, 3);
		screen.feed(b"see http://moo.com. ok\r\nwww.example.com localhost");
		// The space before it and the sentence's dot are not the URL's.
		screen.select((0, 3), (0, 18));
		assert_eq!(screen.selection_url().as_deref(), Some("http://moo.com"));
		screen.select((0, 0), (0, 18));
		assert_eq!(screen.selection_url(), None, "more than the URL");
		screen.select((1, 0), (1, 14));
		assert_eq!(screen.selection_url().as_deref(), Some("http://www.example.com"));
		screen.select((1, 16), (1, 24));
		assert_eq!(screen.selection_url(), None, "localhost without a port");
		screen.select((0, 4), (1, 14));
		assert_eq!(screen.selection_url(), None, "two rows the terminal did not wrap");
		screen.select_rectangle((0, 4), (0, 17));
		assert_eq!(screen.selection_url(), None, "a rectangle");
		screen.clear_selection();
		assert_eq!(screen.selection_url(), None);

		// A URL the terminal wrapped is one across its rows.
		let url = "https://wraps-by-one-char.com";
		let mut screen = Screen::new(30, 3);
		screen.feed(format!("\x1b[1;22H{url}").as_bytes());
		screen.select((0, 21), (1, 19));
		assert_eq!(screen.selection_url().as_deref(), Some(url));
		assert_eq!(screen.url_of(" file:///tmp/a.txt, "), Some("file:///tmp/a.txt".to_owned()));
		assert_eq!(screen.url_of("nope://moo.com"), None, "not a configured scheme");
	}

	#[test]
	fn brackets_around_a_url_stop_at_the_closing_one() {
		for (open, close) in [('(', ')'), ('{', '}'), ('[', ']'), ('<', '>')] {
			let display = format!("{open}http://moo.com{close}");
			// One cell inside the URL, after the opening bracket.
			assert_eq!(
				detect(&display, 0, 2).as_deref(),
				Some("http://moo.com"),
				"display: {display}"
			);
		}
	}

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
		for ch in "“”　、。〈〉《》「」『』【】〔〕〖〗〘〙〚〛〝〞〟！（），．：；？［］｛｝｟｠｡｢｣､"
			.chars()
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
			for (before, after) in [("", ""), ("见。", " ok"), ("（", "）然后"), ("(", ") a/b")]
			{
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
				assert_eq!(
					screen.url_at(0, col).map(|u| u.url).as_deref(),
					expected,
					"{text} at {col}"
				);
			}
		}
	}

	#[test]
	fn trailing_punctuation_is_trimmed_unless_it_belongs_to_the_url() {
		for trailer in [')', '-', '='] {
			let display = format!("http://moo.com{trailer}");
			detect_here(&display, &display);
		}
		for trailer in ['{', '}', '(', '[', '<', '>'] {
			let display = format!("http://moo.com{trailer}");
			detect_here(&display, "http://moo.com");
		}
	}

	#[test]
	fn detects_urls_spanning_wrapped_rows() {
		// The URL starts nine columns before the right edge, so it wraps.
		let url = "https://wraps-by-one-char.com";
		assert_eq!(detect(url, 21, 22).as_deref(), Some(url));
		// An IPv6 literal keeps its brackets, which a plain URL may not have.
		detect_here("http://[::1]:8080", "http://[::1]:8080");
		detect_here("http://[::1]:8080/x", "http://[::1]:8080/x");
		detect_here("http://[::1]:8080/x]y34", "http://[::1]:8080/x");
	}

	#[test]
	fn only_configured_prefixes_are_detected() {
		let config = || Config { url_prefixes: vec!["http".to_owned()], ..Config::default() };
		let mut screen = Screen::with_config(30, 3, config());
		screen.feed(b"ftp://moo.com");
		assert_eq!(screen.url_at(0, 1), None);
		let mut screen = Screen::with_config(30, 3, config());
		screen.feed(b"http://moo.com");
		assert_eq!(screen.url_at(0, 1).map(|u| u.url).as_deref(), Some("http://moo.com"));
	}

	#[test]
	fn excluded_characters_end_a_url() {
		let config = Config { url_excluded_characters: ",".to_owned(), ..Config::default() };
		let mut screen = Screen::with_config(30, 3, config);
		screen.feed(b"http://moo.com,a");
		assert_eq!(screen.url_at(0, 1).map(|u| u.url).as_deref(), Some("http://moo.com"));
	}

	#[test]
	fn hyperlinks_win_over_detected_text() {
		let mut screen = Screen::new(30, 3);
		screen.feed(b"\x1b]8;id=x;http://link.example\x1b\\linked\x1b]8;;\x1b\\ http://moo.com");
		assert_eq!(
			screen.url_at(0, 0),
			Some(CellUrl { url: "http://link.example".to_owned(), hyperlink: true })
		);
		assert_eq!(
			screen.url_at(0, 7),
			Some(CellUrl { url: "http://moo.com".to_owned(), hyperlink: false })
		);
	}

	#[test]
	fn urls_stay_clickable_when_detection_is_off() {
		let config = Config { detect_urls: false, ..Config::default() };
		let mut screen = Screen::with_config(30, 3, config);
		screen.feed(b"http://moo.com");
		assert!(!screen.detect_urls());
		assert_eq!(screen.url_at(0, 1).map(|u| u.url).as_deref(), Some("http://moo.com"));
	}
}
