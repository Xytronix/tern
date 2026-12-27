//! The composer on a phone ([`Env::phone`]): one rounded box, one row while
//! nobody types into it (+, who a message goes to, the microphone, Send) and
//! the draft over that row while somebody does, the model beside + then.
//!
//! omp's nodes stay what they are; [`sync_phone`] adds what a phone's row
//! needs: how full the context is as a ring in the model chip
//! (`span.sf-deco.sf-ctx`), Send grayed while there is nothing to send
//! (`.sf-blank` on the bar), and Send in Stop's place once there is, while a
//! turn runs (`button.sf-deco.sf-send`, `.sf-steers` on the bar). A Send of
//! the program's that takes no tap is `.sf-inert` and hidden. Without a +
//! ([`sync_attach`]) the bar is `.sf-no-attach`: its text leads the row. A
//! composer of nothing but its header is `.sf-view-only`.
//!
//! The bar's facts, modes, level and spending have no room beside a thumb's
//! buttons: the sheet hides them (omp-phone.css) and + lists them
//! ([`View::composer_menu`]).

use super::*;

/// The composer's buttons (its ways back and the links of omp's viewing
/// header among them), whose press is neither a paste ([`composer_hold`]) nor
/// a wish to type: a folded composer stays folded under it.
pub const COMPOSER_BUTTONS: &str = concat!(
	".sf-attach,.sf-send,",
	"[data-role='omp.composer.send'],",
	"[data-role='omp.composer.stop'],",
	"[data-role='omp.composer.skip'],",
	"[data-role='omp.composer.dictation'],",
	"[data-composer-part='exit'],",
	"[data-composer-part='crumb'],",
	"[data-role='omp.composer.focus'] .sf-act"
);

/// What the view adds to a phone's composer row, while drawn.
#[derive(Default)]
pub struct PhoneRow {
	/// The context ring in the model chip.
	ring:   Option<NodeId>,
	/// Send in Stop's place.
	send:   Option<NodeId>,
	/// The program's Send (its node id).
	own:    Option<String>,
	/// The program's Stop (its node id) while it stands in Send's place.
	stop:   Option<String>,
	/// Whether there is nothing to send.
	blank:  bool,
	/// The last tap on Send, until the turn after it ends.
	sent:   Option<Sent>,
	/// Whether a turn runs: the program shows its Stop.
	turn:   bool,
	/// When Stop took the place of a Send just tapped (ms).
	turned: Option<f64>,
}

/// A tap on Send.
struct Sent {
	/// When (ms).
	at:    f64,
	/// The draft it sent, text and number of attachments, as the first pass
	/// after it has them (what was being composed included).
	draft: Option<(String, usize)>,
	/// Whether the draft is another since: the program took it, or somebody
	/// typed on.
	taken: bool,
}

/// How long (ms) a tap on Stop does nothing once it took the place of a Send
/// just tapped: a second tap meant for Send.
const TURN_MS: f64 = 500.0;

impl PhoneRow {
	/// Whether a click on node `id` at `now` does nothing: Send with nothing
	/// to send or tapped already ([`Self::waits`]), Stop just put under the
	/// finger.
	pub(super) fn mutes(&self, id: &str, now: f64) -> bool {
		if self.own.as_deref() == Some(id) {
			return self.blank || self.waits(now);
		}
		self.stop.as_deref() == Some(id) && self.turned.is_some_and(|at| now - at < TURN_MS)
	}

	/// Whether the draft went out and the program has yet to take it. One it
	/// left as it was can be sent again after
	/// [`EXPECT_MS`](kinds::editing::EXPECT_MS).
	fn waits(&self, now: f64) -> bool {
		self
			.sent
			.as_ref()
			.is_some_and(|sent| !sent.taken && now - sent.at < kinds::editing::EXPECT_MS)
	}

	/// Notes a click on node `id` at `now` when that is the program's Send.
	pub(super) fn clicked(&mut self, id: &str, now: f64) {
		if self.own.as_deref() == Some(id) {
			self.send(now);
		}
	}

	fn send(&mut self, now: f64) {
		self.sent = Some(Sent { at: now, draft: None, taken: false });
	}
}

/// One of the composer bar's items, as a row of the + menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerRow {
	/// What it is or says.
	pub label: String,
	/// Its value beside the label; empty for one that says it all.
	pub value: String,
	/// More about it.
	pub title: String,
	/// Its icon.
	pub icon:  Option<Icon>,
	/// What a tap on it runs ([`View::run_composer_row`]); `None` for a mere
	/// fact.
	pub act:   Option<ComposerAct>,
}

/// An action on a composer node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposerAct {
	node: String,
	act:  String,
}

/// What + lists of the composer on a phone, besides what the host adds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerMenu {
	/// Who a message goes to, as the folded composer says it.
	pub title:   String,
	/// The branch as the program tells it, for a host that reads no checkout.
	pub git:     Option<ComposerRow>,
	/// The context, the bar's facts, modes and spending, in that order.
	pub rows:    Vec<ComposerRow>,
	/// The session's thinking level, when it has one.
	pub effort:  Option<EffortRow>,
	/// The host's own items the program wants left out.
	pub without: Without,
}

/// The host's items a composer bar leaves out (its `hostChips`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Without {
	/// The folder.
	pub place: bool,
	/// The checkout.
	pub git:   bool,
	/// The checkout's pull request.
	pub pull:  bool,
}

/// What the host's + sheet adds on a phone ([`Env::offers`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offers {
	/// Pictures and files to attach.
	pub attach: bool,
	/// The folder.
	pub place:  bool,
	/// The checkout.
	pub git:    bool,
}

/// The session's thinking level and the levels it can take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortRow {
	/// The node that has it.
	pub node:   String,
	/// What it is.
	pub label:  String,
	/// The level it is at.
	pub level:  String,
	/// The levels to pick from; empty when a tap steps to the next one.
	pub levels: Vec<(String, ComposerAct)>,
	/// What a tap runs without levels to pick from.
	pub step:   Option<ComposerAct>,
}

/// `node`'s click action, as a click on it runs it: a `button` that is
/// disabled or busy has none.
fn click(node: &Node) -> Option<ComposerAct> {
	let act = if node.kind() == Kind::Button {
		kinds::button::sends(node)?
	} else {
		Props(node.props()).obj("actions")?.str("click")?.to_owned()
	};
	Some(ComposerAct { node: node.id().to_owned(), act })
}

/// Whether the program shows `node` itself (`hidden` unset), whatever the
/// phone's sheet leaves out of the row.
fn shown(node: &Node) -> bool {
	!Props(node.props()).flag("hidden")
}

/// Whether the program shows `node` and everything around it.
fn reachable(doc: &Document, node: &Node) -> bool {
	std::iter::successors(Some(node), |n| doc.get(n.parent()?)).all(shown)
}

/// The marks of `meter` that act, each with its action.
fn acting_marks(meter: &Node) -> impl Iterator<Item = (Props<'_>, &str)> {
	Props(meter.props()).arr("marks").iter().filter_map(|mark| {
		let mark = Props(mark.as_object()?);
		Some((mark, mark.str("act")?))
	})
}

/// Whether a phone's composer has a row to fold to: its bar. One without (a
/// read-only view of a subagent: a header with the way back) stays open. A
/// question in the composer's place folds as its own sheet has it.
pub(super) fn has_row(st: &State, doc: &Document) -> bool {
	composer_bar(st, doc).is_some()
		|| composer_node(st, doc).is_some_and(|col| {
			part::asks(col)
				|| col
					.role()
					.is_some_and(|role| role.starts_with("omp.editor.ask"))
		})
}

/// The dock composer's context meter.
fn context<'d>(doc: &'d Document, col: &'d Node) -> Option<&'d Node> {
	doc.children(col)
		.find(|n| n.role() == Some("omp.composer.context") && shown(n))
}

/// Whether composer `col` holds nothing to send: its field shows blank text
/// (typed here, not yet the program's, counts, as does what an input method
/// still composes: Send commits it first) and no attachment waits.
fn blank(cx: &Cx<'_>, col: &Node) -> bool {
	let doc = cx.doc();
	let text = part::field(doc, col)
		.and_then(|n| Some((n.id(), cx.st.nodes.get(n.id())?)))
		.is_some_and(|(id, m)| {
			cx.st.editing.composing.as_deref() == Some(id) || !kinds::editor::is_blank(cx.ui, m)
		});
	let attached = find(doc, col, |n| part::composer(n) == Some("attachments"))
		.is_some_and(|n| shown(n) && doc.children(n).next().is_some());
	!text && !attached
}

/// What composer `col` holds to send: its text and number of attachments.
fn draft(cx: &Cx<'_>, col: &Node) -> (String, usize) {
	let doc = cx.doc();
	let text = part::field(doc, col)
		.and_then(|n| kinds::editor::held(cx.ui, cx.st.nodes.get(n.id())?))
		.unwrap_or_default();
	let attached = find(doc, col, |n| part::composer(n) == Some("attachments"))
		.map_or(0, |n| doc.children(n).count());
	(text, attached)
}

/// The program's Send in composer bar `bar`: its node and as drawn.
fn program_send<'d>(cx: &Cx<'d>, bar: &'d Node) -> Option<(&'d Node, NodeId)> {
	let send = cx
		.doc()
		.children(bar)
		.find(|n| n.role() == Some("omp.composer.send"))?;
	Some((send, cx.st.nodes.get(send.id())?.el))
}

/// Keeps a phone's composer row (see the module docs); true when the DOM
/// changed. Runs once the editor drew what was typed, after [`sync_attach`].
pub(super) fn sync_phone(cx: &mut Cx<'_>) -> bool {
	let before = cx.ui.generation();
	let doc = cx.doc();
	let col = composer_node(cx.st, doc);
	if let Some(col) = col
		&& let Some(el) = cx.st.nodes.get(col.id()).map(|m| m.el)
	{
		let bare = cx.env.phone && !has_row(cx.st, doc) && part::field(doc, col).is_none();
		cx.ui.toggle_class(el, "sf-view-only", bare);
	}
	let found = col.zip(composer_bar(cx.st, doc)).and_then(|(col, bar)| {
		let el = cx.st.nodes.get(bar.id())?.el;
		Some((col, bar, el))
	});
	let mut row = std::mem::take(&mut cx.st.composer.phone);
	row.ring.take_if(|el| !cx.ui.contains(*el));
	row.send.take_if(|el| !cx.ui.contains(*el));
	let Some((col, bar, el)) = found.filter(|_| cx.env.phone) else {
		for el in [row.ring, row.send].into_iter().flatten() {
			cx.ui.remove(el);
		}
		if let Some((_, bar, el)) = found {
			for class in ["sf-blank", "sf-steers", "sf-no-attach"] {
				cx.ui.remove_class(el, class);
			}
			if let Some((node, send)) = program_send(cx, bar) {
				cx.ui.remove_class(send, "sf-inert");
				// A disabled button's own says so in every layout.
				let disabled = node.kind() == Kind::Button
					&& kinds::button::disabled(Props(node.props())).is_some();
				if !disabled {
					cx.ui.remove_attr(send, "aria-disabled");
				}
			}
		}
		return cx.ui.generation() != before;
	};
	let child = |role: &str| doc.children(bar).find(|n| n.role() == Some(role));
	let blank = blank(cx, col);
	cx.ui.toggle_class(el, "sf-blank", blank);
	let plus = cx.st.composer.attach.is_some();
	cx.ui.toggle_class(el, "sf-no-attach", !plus);
	let send = program_send(cx, bar);
	let inert = send.is_some_and(|(node, _)| click(node).is_none());
	if let Some((_, el)) = send {
		cx.ui.toggle_class(el, "sf-inert", inert);
		let off = blank || inert;
		cx.ui
			.set_attr(el, "aria-disabled", if off { "true" } else { "false" });
	}
	row.blank = blank;
	let turn = child("omp.composer.stop").is_some_and(shown);
	if std::mem::replace(&mut row.turn, turn) && !turn {
		row.sent = None;
	}
	let own = send.map(|(node, _)| node.id());
	if row.own.as_deref() != own {
		row.own = own.map(str::to_owned);
	}
	if let Some(sent) = row.sent.as_mut().filter(|sent| !sent.taken) {
		let now = draft(cx, col);
		sent.taken = blank || sent.draft.as_ref().is_some_and(|was| *was != now);
		sent.draft.get_or_insert(now);
	}
	// The microphone the program records with is its own machine's: a mic to
	// tap shows only where that is this one. One recording already can be
	// stopped from anywhere.
	if let Some(node) = child("omp.composer.dictation")
		&& let Some(mic) = cx.st.nodes.get(node.id()).map(|m| m.el)
	{
		let idle = Props(node.props()).tone().is_none();
		cx.ui
			.toggle_class(mic, "sf-elsewhere", idle && !cx.env.run_code);
	}
	// A program that shows its own Send beside Stop needs no other; one that
	// takes no tap is hidden.
	let own_send = !inert && send.is_some_and(|(node, _)| shown(node));
	let steers = !blank
		&& !own_send
		&& child("omp.composer.stop").is_some_and(shown)
		&& part::takes_submit(doc, col);
	cx.ui.toggle_class(el, "sf-steers", steers);
	let stop = child("omp.composer.stop")
		.filter(|n| shown(n) && !steers && !own_send)
		.map(Node::id);
	if row.stop.as_deref() != stop {
		let now = cx.ui.now;
		row.turned = row
			.sent
			.as_ref()
			.filter(|sent| now - sent.at < kinds::editing::EXPECT_MS)
			.map(|_| now);
		row.stop = stop.map(str::to_owned);
	}
	sync_send(cx, &mut row, el, steers);
	let chip = doc
		.children(bar)
		.find(|n| part::composer(n) == Some("model"));
	sync_ring(cx, &mut row, chip, context(doc, col));
	cx.st.composer.phone = row;
	cx.ui.generation() != before
}

/// Send in Stop's place while a turn runs and something waits to be sent:
/// the composer's own `submit`, which steers the turn.
fn sync_send(cx: &mut Cx<'_>, row: &mut PhoneRow, bar: NodeId, on: bool) {
	if !on {
		if let Some(el) = row.send.take() {
			cx.ui.remove(el);
		}
		return;
	}
	let el = *row.send.get_or_insert_with(|| {
		let el = cx.ui.create(Tag::Button);
		cx.ui.add_class(el, "sf-deco");
		cx.ui.add_class(el, "sf-send");
		cx.ui.set_attr(el, "aria-label", tr!("view_composer.send"));
		cx.ui.set_attr(el, "title", tr!("view_composer.send"));
		chips::append_icon(cx.ui, el, Icon::ArrowUp);
		cx.on(el, EventKind::PointerDown, |_, _, ev| ev.keep_focus());
		cx.on(el, EventKind::Click, |st, ui, ev| {
			ev.stop();
			if st.composer.phone.waits(ui.now) {
				return;
			}
			let col = st.composer.ids.borrow().col.as_deref().map(str::to_owned);
			if let Some(col) = col {
				st.composer.phone.send(ui.now);
				run_action(st, ui, &col, "submit", ev);
			}
		});
		el
	});
	if cx.ui.children(bar).last() != Some(&el) {
		cx.ui.append(bar, el);
	}
}

/// How full the context is, as a ring leading model chip `chip` in place of
/// the model's icon.
fn sync_ring(cx: &mut Cx<'_>, row: &mut PhoneRow, chip: Option<&Node>, meter: Option<&Node>) {
	let doc = cx.doc();
	let host = chip.and_then(|n| cx.st.nodes.get(n.id())).map(|m| m.el);
	// omp's glyph for "a model" says nothing beside the ring; a provider's
	// logo in its place stays.
	let parts = chip.into_iter().flat_map(|chip| doc.children(chip));
	for icon in parts.filter(|n| n.kind() == Kind::Icon) {
		if let Some(m) = cx.st.nodes.get(icon.id()) {
			let model = Props(icon.props()).str("name") == Some("model");
			cx.ui
				.toggle_class(m.el, "sf-model-icon", model && meter.is_some());
		}
	}
	let (Some(host), Some(meter)) = (host, meter) else {
		if let Some(el) = row.ring.take() {
			cx.ui.remove(el);
		}
		return;
	};
	let el = *row.ring.get_or_insert_with(|| {
		let el = cx.ui.create(Tag::Span);
		cx.ui.add_class(el, "sf-deco");
		cx.ui.add_class(el, "sf-ctx");
		cx.ui.set_attr(el, "role", "img");
		el
	});
	// The sheet's `order` keeps it leading: a text that fits its name draws
	// its runs before any child it does not know.
	if cx.ui.parent(el) != Some(host) {
		let first = cx.ui.children(host).first().copied();
		cx.ui.insert_before(host, el, first);
		if let Some(m) = chip.and_then(|n| cx.st.nodes.get_mut(n.id())) {
			m.decor = Some(el);
		}
	}
	let p = Props(meter.props());
	let value = p.num("value");
	let share = value.unwrap_or(0.0).clamp(0.0, 1.0) as f32;
	cx.ui.style(el).var("--sf-ctx", share);
	let at = |level: &str| p.obj("thresholds")?.num(level);
	let level = kinds::meter::level(value, at("warn"), at("bad"));
	cx.ui.patch_attr(el, "data-level", level);
	let label = p
		.str("title")
		.and_then(|t| t.lines().next())
		.or_else(|| p.str("label"))
		.unwrap_or_default();
	cx.ui.set_attr(el, "aria-label", label.to_owned());
}

/// `node` as a row of the + menu: what it says, its icon and its click;
/// `None` for one that says nothing or that the program hides.
fn row_of(doc: &Document, node: &Node) -> Option<ComposerRow> {
	if !shown(node) {
		return None;
	}
	let p = Props(node.props());
	let title = p.str("title").unwrap_or_default();
	let text = tree_text(doc, node, shown).replace('\n', " ");
	let label = match text.trim() {
		"" => title.lines().next()?,
		text => text,
	};
	let icon = p.str("icon").or_else(|| {
		doc.children(node)
			.find(|n| n.kind() == Kind::Icon && shown(n))
			.and_then(|n| Props(n.props()).str("name"))
	});
	Some(ComposerRow {
		label: label.to_owned(),
		value: String::new(),
		title: title.to_owned(),
		icon:  icon.and_then(crate::icons::named),
		act:   click(node),
	})
}

/// The rows of the bar's extras `node`: one for each fact in it, or one for
/// all of it when it holds none or is what a tap acts on.
fn extras_rows(doc: &Document, node: &Node) -> Vec<ComposerRow> {
	let rows: Vec<_> = doc.children(node).filter_map(|n| row_of(doc, n)).collect();
	let whole = click(node).is_some() && rows.iter().all(|row| row.act.is_none());
	if rows.is_empty() || whole {
		return row_of(doc, node).into_iter().collect();
	}
	rows
}

/// The bar's rate `node`: its number beside what it is, or what it says when
/// it has no number.
fn rate_row(doc: &Document, node: &Node) -> Option<ComposerRow> {
	let p = Props(node.props());
	let title = p
		.str("title")
		.and_then(|t| t.lines().next())
		.unwrap_or_default();
	let mut row = match p.num("value") {
		Some(rate) => {
			let rate = format!("{rate:.0} {}", p.str("unit").unwrap_or_default());
			let rate = rate.trim_end().to_owned();
			let (label, value) = if title.is_empty() {
				(rate, String::new())
			} else {
				(title.to_owned(), rate)
			};
			ComposerRow { label, value, title: String::new(), icon: None, act: click(node) }
		},
		None => row_of(doc, node)?,
	};
	row.icon = row.icon.or(Some(Icon::Gauge));
	Some(row)
}

/// Whether + has anything to list on a phone, of the host's ([`Env::offers`],
/// [`Env::tags`]) or the bar's own ([`View::composer_menu`]).
pub(super) fn lists(cx: &Cx<'_>) -> bool {
	let (env, doc) = (cx.env, cx.doc());
	let bar = composer_bar(cx.st, doc);
	env.offers.attach
		|| !env.tags.profile.is_empty()
		|| (env.offers.place && takes_chip(bar, "place"))
		|| (env.offers.git && takes_chip(bar, "git"))
		|| (env.tags.pull.is_some() && takes_chip(bar, "pull"))
		|| View::menu(cx.st, doc)
			.is_some_and(|m| m.git.is_some() || m.effort.is_some() || !m.rows.is_empty())
}

impl View {
	/// What + lists of the dock's composer on a phone: what its one row has
	/// no room for. `None` while there is no composer.
	pub fn composer_menu(&self, surface: &Surface) -> Option<ComposerMenu> {
		Self::menu(&self.st.borrow(), surface.doc())
	}

	/// [`View::composer_menu`] of `doc`.
	fn menu(st: &State, doc: &Document) -> Option<ComposerMenu> {
		let col = composer_node(st, doc)?;
		let mut menu = ComposerMenu {
			title: st
				.composer
				.caption
				.as_ref()
				.map_or_default(|c| c.name.clone()),
			..ComposerMenu::default()
		};
		if let Some(meter) = context(doc, col) {
			let p = Props(meter.props());
			let total = text::plain(&p.text("total"));
			let value = [p.str("label").unwrap_or_default(), &total]
				.into_iter()
				.filter(|part| !part.is_empty())
				.collect::<Vec<_>>()
				.join(" / ");
			menu.rows.push(ComposerRow {
				label: tr!("picker_phone.context").into_owned(),
				value,
				title: p.str("title").unwrap_or_default().to_owned(),
				icon: Some(Icon::Layers),
				act: click(meter),
			});
			// A mark that acts: the compaction waiting for the next send,
			// which its tap cancels.
			for (mark, act) in acting_marks(meter) {
				let Some(title) = mark.str("title") else {
					continue;
				};
				menu.rows.push(ComposerRow {
					label: title.to_owned(),
					value: String::new(),
					title: title.to_owned(),
					icon:  mark.str("icon").and_then(crate::icons::named),
					act:   Some(ComposerAct { node: meter.id().to_owned(), act: act.to_owned() }),
				});
			}
		}
		let Some(bar) = composer_bar(st, doc) else {
			return Some(menu);
		};
		menu.without = Without {
			place: !takes_chip(Some(bar), "place"),
			git:   !takes_chip(Some(bar), "git"),
			pull:  !takes_chip(Some(bar), "pull"),
		};
		menu.effort = effort_row(st, doc);
		for node in doc.children(bar).filter(|n| shown(bar) && shown(n)) {
			match part::composer(node) {
				Some("extras") => {
					for row in extras_rows(doc, node) {
						if row.act.as_ref().is_some_and(|a| a.act == "status.git") {
							menu.git = Some(row);
						} else {
							menu.rows.push(row);
						}
					}
				},
				Some("rate") => menu.rows.extend(rate_row(doc, node)),
				// The level's own row says what this one holds ([`effort_row`]).
				Some("effort") if menu.effort.as_ref().is_some_and(|e| e.node == node.id()) => {},
				Some("effort") => {
					menu.rows.extend(
						row_of(doc, node)
							.map(|row| ComposerRow { icon: row.icon.or(Some(Icon::Brain)), ..row }),
					);
				},
				Some("usage") => {
					if let Some(mut row) = row_of(doc, node) {
						// Its title names what the bare amount is; omp's repeats
						// the amount.
						if let Some(title) = row.title.lines().next() {
							let amount = std::mem::replace(&mut row.label, title.to_owned());
							if !title.contains(&amount) {
								row.value = amount;
							}
						}
						row.icon = row.icon.or(Some(Icon::Gauge));
						menu.rows.push(row);
					}
				},
				_ if node.role() == Some("omp.composer.mode") => {
					menu.rows.extend(row_of(doc, node));
				},
				_ => {},
			}
		}
		Some(menu)
	}

	/// Runs `act`, a row's of [`View::composer_menu`], on the next sync, as a
	/// click on the item does. False, and nothing runs, once the program has
	/// taken the item away, hidden it, made it inert or withdrawn the action
	/// since it was listed.
	pub fn run_composer_row(&mut self, surface: &Surface, act: &ComposerAct) -> bool {
		let doc = surface.doc();
		let mut st = self.st.borrow_mut();
		let offered = doc.get(&act.node).is_some_and(|node| {
			reachable(doc, node)
				&& (click(node).as_ref() == Some(act)
					|| acting_marks(node).any(|(_, mark)| mark == act.act)
					|| effort_row(&st, doc)
						.is_some_and(|effort| effort.levels.iter().any(|(_, level)| level == act)))
		});
		if !offered {
			return false;
		}
		queue_act(&mut st, &act.node, None, &act.act, Modifiers::default());
		st.dirty = true;
		true
	}
}

/// The session's thinking level: a program that cycles it as omp does
/// (`thinking.cycle`) takes one by name too, another just steps.
fn effort_row(st: &State, doc: &Document) -> Option<EffortRow> {
	let session = kinds::effort::session(st, doc)?;
	let node = doc.get(&session.node).filter(|n| reachable(doc, n))?;
	let step = click(node);
	let named = step.as_ref().is_some_and(|s| s.act == "thinking.cycle");
	let levels = kinds::effort::LEVELS
		.iter()
		.zip(session.available)
		.filter(|&(_, offered)| named && offered)
		.map(|(&(level, _), _)| {
			let act = kinds::effort::set_act(level);
			(level.to_owned(), ComposerAct { node: session.node.clone(), act })
		})
		.collect();
	Some(EffortRow {
		node: session.node,
		label: tr!("effort.thinking_effort").into_owned(),
		level: session.level,
		levels,
		step,
	})
}
