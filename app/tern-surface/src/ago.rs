//! Past moments (`elapsed` `format:"ago"`): `5m ago` within the hour, then the
//! clock time, with its date on another day, all in the viewer's time zone.
//!
//! A moment on screen asks for a wakeup when its own text changes: once a
//! minute within the hour, then at midnight; those of other days and those off
//! screen ask for none.

use jiff::{Timestamp, Zoned, tz::TimeZone};
use stencil_hash::HashMap;
use stencil_i18n::tr;
use stencil_time::{Format, clock};
use stencil_ui::{Document, NodeId};

use crate::kinds::calendar;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

fn at(ms: i64) -> Timestamp {
	Timestamp::from_millisecond(ms).unwrap_or_default()
}

/// `then`'s time of day, to the second when `seconds`; a 12-hour clock names
/// the half of the day in the interface language.
fn time_of_day(then: &Zoned, hour12: bool, seconds: bool) -> String {
	let format = match (hour12, seconds) {
		(false, false) => "%H:%M",
		(false, true) => "%H:%M:%S",
		(true, false) => "%-I:%M",
		(true, true) => "%-I:%M:%S",
	};
	let time = then.strftime(format).to_string();
	if !hour12 {
		time
	} else if then.hour() < 12 {
		tr!("clock.am", time = time)
	} else {
		tr!("clock.pm", time = time)
	}
}

/// The moment `then` (Unix ms) as read at `now` in `zone`; one ahead of `now`
/// is now.
pub fn text(then: i64, now: i64, zone: &TimeZone, hour12: bool) -> String {
	let age = now.saturating_sub(then).max(0);
	if age < MINUTE {
		return stencil_time::ago(0, 0, Format::PROSE);
	}
	if age < HOUR {
		return stencil_time::minutes_ago(age / MINUTE);
	}
	let then = at(then).to_zoned(zone.clone());
	let time = time_of_day(&then, hour12, false);
	let (day, today) = (then.date(), at(now).to_zoned(zone.clone()).date());
	if day == today {
		return time;
	}
	let date = if day.year() == today.year() {
		calendar::short(day)
	} else {
		calendar::long(day)
	};
	tr!("clock.date_time", date = date, time = time)
}

/// The moment `then` in full, to the second.
fn full(then: i64, zone: &TimeZone, hour12: bool) -> String {
	let then = at(then).to_zoned(zone.clone());
	let time = time_of_day(&then, hour12, true);
	tr!("clock.date_time", date = calendar::long(then.date()), time = time)
}

/// Ms from `now` until `then`'s text next changes, `None` when it never does.
fn wait(then: i64, now: i64, zone: &TimeZone) -> Option<i64> {
	if now.saturating_sub(then) < HOUR {
		return Some(MINUTE - now.saturating_sub(then) % MINUTE);
	}
	let today = at(now).to_zoned(zone.clone());
	if at(then).to_zoned(zone.clone()).date() != today.date() {
		return None;
	}
	let midnight = today.tomorrow().ok()?.start_of_day().ok()?;
	Some(midnight.timestamp().as_millisecond().saturating_sub(now))
}

/// What the texts on screen were written for.
struct Drawn {
	/// When they were written, and when the first of them changes (Unix ms).
	span:   std::ops::Range<i64>,
	zone:   TimeZone,
	/// The language's revision ([`stencil_i18n::revision`]).
	locale: u64,
}

/// A view's mounted past moments.
#[derive(Default)]
pub struct Agos {
	/// Element and moment (Unix ms) by node id.
	map:              HashMap<String, (NodeId, i64)>,
	/// The texts as last written.
	drawn:            Option<Drawn>,
	/// The viewer reads a 12-hour clock.
	hour12:           bool,
	/// How far (ms) the time they are told at is ahead of the wall clock
	/// ([`crate::View::set_wall_ahead`]).
	pub(crate) ahead: i64,
	/// One was shown since the last tick, perhaps before its first layout: that
	/// tick asks for its wakeup wherever it is.
	fresh:            bool,
}

impl Agos {
	/// The time (Unix ms) the moments are told at.
	pub(crate) fn now(&self) -> i64 {
		clock::now().as_millisecond().saturating_add(self.ahead)
	}

	/// Follows the viewer's clock convention: a change has the next tick
	/// rewrite the texts.
	pub(crate) fn set_hour12(&mut self, hour12: bool) {
		if self.hour12 != hour12 {
			self.hour12 = hour12;
			self.drawn = None;
		}
	}

	/// Shows node `id`'s moment `then` in `el`; `None` (its time is not known)
	/// shows nothing.
	pub(crate) fn show(&mut self, ui: &mut Document, id: &str, el: NodeId, then: Option<i64>) {
		self.fresh = true;
		if let Some(then) = then {
			self.map.insert(id.to_owned(), (el, then));
			self.write(ui, el, then, self.now(), &clock::zone());
		} else {
			self.map.remove(id);
			ui.commit_text(el, "");
			ui.remove_attr(el, "title");
		}
	}

	fn write(&self, ui: &mut Document, el: NodeId, then: i64, now: i64, zone: &TimeZone) {
		ui.commit_text(el, &text(then, now, zone, self.hour12));
		ui.set_attr(el, "title", full(then, zone, self.hour12));
	}

	pub(crate) fn remove(&mut self, id: &str) {
		self.map.remove(id);
	}

	/// Rewrites the texts once the minute, the time zone, the language or the
	/// clock convention changed; returns the document time (ms) one on screen
	/// next changes at.
	pub(crate) fn tick(&mut self, ui: &mut Document, now: f64) -> Option<f64> {
		if self.map.is_empty() {
			return None;
		}
		self.tick_at(ui, now, self.now(), clock::zone())
	}

	fn tick_at(&mut self, ui: &mut Document, now: f64, wall: i64, zone: TimeZone) -> Option<f64> {
		let fresh = std::mem::take(&mut self.fresh);
		let locale = stencil_i18n::revision();
		let current = self
			.drawn
			.as_ref()
			.is_some_and(|d| d.span.contains(&wall) && d.zone == zone && d.locale == locale);
		if fresh || !current {
			let mut due = i64::MAX;
			for &(el, then) in self.map.values() {
				self.write(ui, el, then, wall, &zone);
				due = due.min(wait(then, wall, &zone).map_or(i64::MAX, |ms| wall.saturating_add(ms)));
			}
			self.drawn = Some(Drawn { span: wall..due, zone: zone.clone(), locale });
		}
		let wait = self
			.map
			.values()
			.filter(|(el, _)| {
				fresh
					|| ui
						.visible_part(*el)
						.is_some_and(|[top, bottom]| bottom > top)
			})
			.filter_map(|&(_, then)| wait(then, wall, &zone))
			.min()?;
		#[expect(clippy::cast_precision_loss, reason = "a day of ms at most")]
		Some(now + wait as f64)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn zone(name: &str) -> TimeZone {
		TimeZone::get(name).expect("a bundled zone")
	}

	fn ms(text: &str) -> i64 {
		text.parse::<Timestamp>().expect("a time").as_millisecond()
	}

	#[test]
	fn a_moment_reads_in_the_viewers_zone_whatever_the_hosts() {
		let (cet, pst) = (zone("Europe/Amsterdam"), zone("America/Los_Angeles"));
		let then = ms("2026-12-24T13:32:00Z");
		let read = |now: &str, zone, hour12| text(then, ms(now), zone, hour12);
		assert_eq!(read("2026-12-24T13:32:59Z", &cet, false), "just now");
		assert_eq!(read("2026-12-24T13:37:30Z", &cet, false), "5m ago");
		assert_eq!(read("2026-12-24T14:31:59Z", &cet, false), "59m ago");
		assert_eq!(read("2026-12-24T14:32:00Z", &cet, false), "14:32");
		assert_eq!(read("2026-12-24T14:32:00Z", &pst, false), "05:32");
		assert_eq!(read("2026-12-24T14:32:00Z", &cet, true), "2:32 PM");
		assert_eq!(read("2026-12-24T23:00:00Z", &cet, false), "Dec 24, 14:32");
		assert_eq!(read("2026-12-24T23:00:00Z", &pst, false), "05:32", "still that day there");
		assert_eq!(read("2027-01-02T12:00:00Z", &cet, false), "Dec 24, 2026, 14:32");
		assert_eq!(read("2026-12-24T10:00:00Z", &cet, false), "just now", "one ahead is now");
		assert_eq!(full(then, &cet, false), "Dec 24, 2026, 14:32:00");
	}

	#[test]
	fn a_12_hour_clock_names_the_half_of_the_day_in_the_viewers_language() {
		let utc = TimeZone::UTC;
		let read = |tag: &str, then: &str| {
			let (then, now) = (ms(then), ms("2026-12-25T23:00:00Z"));
			let locale = stencil_i18n::Locale::parse(tag).expect("a language");
			stencil_i18n::with_locale(locale, || (text(then, now, &utc, true), full(then, &utc, true)))
		};
		let (today, title) = read("ko", "2026-12-25T14:32:05Z");
		assert_eq!(today, "오후 2:32");
		assert!(title.ends_with(" 오후 2:32:05"), "{title}");
		let (yesterday, _) = read("ko", "2026-12-24T14:32:00Z");
		assert!(yesterday.ends_with(" 오후 2:32"), "{yesterday}");
		assert_eq!(read("ko", "2026-12-25T00:05:00Z").0, "오전 12:05");
		assert_eq!(read("zh-Hans", "2026-12-25T12:05:00Z").0, "下午12:05");
		assert_eq!(read("sv", "2026-12-25T11:59:00Z").0, "11:59 fm");
	}

	#[test]
	fn a_daylight_saving_change_keeps_each_moments_own_offset() {
		// Clocks went back at 01:00Z: 02:30 came twice.
		let cet = zone("Europe/Amsterdam");
		let now = ms("2026-10-25T12:00:00Z");
		assert_eq!(text(ms("2026-10-25T00:30:00Z"), now, &cet, false), "02:30");
		assert_eq!(text(ms("2026-10-25T01:30:00Z"), now, &cet, false), "02:30");
		assert_eq!(text(ms("2026-10-24T22:30:00Z"), now, &cet, false), "00:30");
		// That day has 25 hours: midnight is 11 h after 12:00Z.
		assert_eq!(wait(ms("2026-10-25T00:30:00Z"), now, &cet), Some(11 * HOUR));
	}

	#[test]
	fn moments_wake_by_the_minute_then_at_midnight_then_never() {
		let utc = TimeZone::UTC;
		let now = ms("2026-12-24T13:32:20Z");
		assert_eq!(wait(now - 5 * MINUTE, now, &utc), Some(MINUTE));
		assert_eq!(wait(now - 7 * MINUTE - 9000, now, &utc), Some(51_000));
		assert_eq!(wait(now - 2 * HOUR, now, &utc), Some(ms("2026-12-25T00:00:00Z") - now));
		assert_eq!(wait(now - 30 * HOUR, now, &utc), None);
	}

	#[test]
	fn a_zone_change_rewrites_the_texts_and_rows_off_screen_ask_for_no_wakeup() {
		let mut ui = Document::new();
		let el = ui.create(stencil_ui::Tag::Span);
		let body = ui.body();
		ui.append(body, el);
		let mut agos = Agos::default();
		agos
			.map
			.insert("a".to_owned(), (el, ms("2026-12-24T13:32:00Z")));
		let now = ms("2026-12-24T16:00:00Z");
		assert_eq!(agos.tick_at(&mut ui, 0.0, now, zone("Europe/Amsterdam")), None, "never laid out");
		assert_eq!(ui.text_content(el), "14:32");
		agos.tick_at(&mut ui, 1.0, now, zone("America/Los_Angeles"));
		assert_eq!(ui.text_content(el), "05:32");
	}

	#[test]
	fn a_language_change_rewrites_a_moment_of_another_day() {
		let mut ui = Document::new();
		let el = ui.create(stencil_ui::Tag::Span);
		let body = ui.body();
		ui.append(body, el);
		let mut agos = Agos::default();
		agos
			.map
			.insert("a".to_owned(), (el, ms("2026-12-24T14:32:00Z")));
		let now = ms("2026-12-26T12:00:00Z");
		agos.tick_at(&mut ui, 0.0, now, TimeZone::UTC);
		assert_eq!(ui.text_content(el), "Dec 24, 14:32");
		// The language of this thread alone, and the revision any change of
		// language moves.
		stencil_i18n::set_system_locales(["de"]);
		stencil_i18n::with_locale(stencil_i18n::Locale::parse("de").expect("German"), || {
			agos.tick_at(&mut ui, 1.0, now, TimeZone::UTC);
		});
		assert_eq!(ui.text_content(el), "24. Dez, 14:32");
		let title = ui
			.attr(el, "title")
			.and_then(|v| v.text().map(|t| t.into_owned()));
		assert!(title.is_some_and(|t| t.starts_with("24. Dez")));
	}

	#[test]
	fn a_moment_scrolled_out_of_view_asks_for_no_wakeup_until_it_is_back() {
		let mut ui = Document::new();
		ui.set_viewport(200.0, 100.0, 1.0);
		let body = ui.body();
		let [scroller, el, rest] = [(); 3].map(|()| ui.create(stencil_ui::Tag::Div));
		ui.set_attr(scroller, "style", "height: 40px; overflow-y: auto");
		ui.set_attr(el, "style", "height: 20px");
		ui.set_attr(rest, "style", "height: 400px");
		ui.append(body, scroller);
		ui.append(scroller, el);
		ui.append(scroller, rest);
		let now = ms("2026-12-24T13:32:20Z");
		let mut agos = Agos { fresh: true, ..Agos::default() };
		agos.map.insert("a".to_owned(), (el, now - 5 * MINUTE));
		let mut due = |ui: &mut Document| agos.tick_at(ui, 0.0, now, TimeZone::UTC);
		assert_eq!(due(&mut ui), Some(60_000.0), "just shown, not laid out yet");
		ui.update(0.0);
		assert_eq!(due(&mut ui), Some(60_000.0));
		ui.set_scroll(scroller, 0.0, 200.0);
		ui.update(1.0);
		assert_eq!(due(&mut ui), None);
		ui.set_scroll(scroller, 0.0, 0.0);
		ui.update(2.0);
		assert_eq!(due(&mut ui), Some(60_000.0));
	}

	#[test]
	fn a_text_changes_when_its_own_minute_is_over_not_the_clocks() {
		let mut ui = Document::new();
		let el = ui.create(stencil_ui::Tag::Span);
		let body = ui.body();
		ui.append(body, el);
		let then = ms("2026-12-24T13:32:05Z");
		let mut agos = Agos::default();
		agos.map.insert("a".to_owned(), (el, then));
		for (after, reads) in [
			(2000, "just now"),
			(55_000, "just now"),
			(60_000, "1m ago"),
			(119_999, "1m ago"),
			(120_000, "2m ago"),
		] {
			agos.tick_at(&mut ui, 0.0, then + after, TimeZone::UTC);
			assert_eq!(ui.text_content(el), reads, "{after} ms later");
		}
	}
}
