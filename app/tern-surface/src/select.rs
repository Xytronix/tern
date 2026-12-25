//! Text a finger selected in a chat message on the phone, as the host's edit
//! menu over it needs it ([`View::held`]).
//!
//! The menu copies the whole message, opens the hold menu
//! ([`crate::hold`]) or a code block's page ([`crate::page`]) through the view.

use stencil_term::{
	Document, Kind, Node, Surface,
	surface::part::{self, Chat},
};
use stencil_ui::{Document as UiDocument, NodeId, TextPos};

use crate::{
	Haptic,
	hold::{self, CodeAt},
	kinds,
	notes::{self, Of, Selected},
	page::{self, Content},
	props::Props,
	view::{self, Output, View},
};

/// The chat message a selection is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
	/// Its node id.
	pub id:   String,
	/// Its element.
	pub el:   NodeId,
	/// Whether the user sent it.
	pub user: bool,
	/// How it copies whole; `None` while its turn still runs.
	pub copy: Option<HeldCopy>,
}

/// How a [`Held`] message copies whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeldCopy {
	/// The program's own copy action `act` on node `id`.
	Act {
		/// The node.
		id:  String,
		/// Its action.
		act: String,
	},
	/// This text, for a message whose program offers no action.
	Text(String),
}

/// The element of the message that `at` is in: the nearest prompt or reply.
pub fn message(ui: &UiDocument, at: NodeId) -> Option<NodeId> {
	ui.closest(at, "[data-chat-part='prompt'],[data-chat-part='reply']")
}

/// The code block element that `at` is in.
pub fn code(ui: &UiDocument, at: NodeId) -> Option<NodeId> {
	ui.closest(at, ".sf-md .md .code")
}

impl View {
	/// The message of `surface`, which this view draws, that `at` is in.
	pub fn held(&self, ui: &UiDocument, surface: &Surface, at: NodeId) -> Option<Held> {
		let el = message(ui, at)?;
		let id = ui.attr(el, "data-id")?.text()?.into_owned();
		let doc = surface.doc();
		let node = doc.get(&id)?;
		let user = part::chat(node) == Some(Chat::Prompt);
		let copy = if surface.listens() || surface.is_hibernated() {
			copying(doc, node, user, surface.speaks_omp())
		} else {
			// No program is left to run its copy action.
			own_text(doc, node)
		};
		Some(Held { id, el, user, copy })
	}

	/// The Markdown source of what the window's text selection covers of
	/// message `id` of `surface`, per node; empty when some of it has none.
	pub fn held_source(&self, ui: &UiDocument, surface: &Surface, id: &str) -> Vec<Selected> {
		let st = self.st.borrow();
		let doc = surface.doc();
		let mut out = Vec::new();
		let mut take = |node: &Node| {
			if node.kind() != Kind::Md {
				return true;
			}
			if let Some(m) = st.nodes.get(node.id()) {
				out.extend(notes::selected(ui, doc, node, m));
			}
			false
		};
		if let Some(message) = doc.get(id)
			&& take(message)
		{
			hold::walk(doc, message, &mut take);
		}
		if out.iter().any(|part| part.range.of != Of::Source) {
			out.clear();
		}
		out
	}

	/// The ends of the text now drawn from `source` ([`Self::held_source`]):
	/// Markdown that closed or opened around it moved them. `None` once the
	/// source there is another.
	pub fn drawn_from(&self, ui: &UiDocument, source: &[Selected]) -> Option<(TextPos, TextPos)> {
		let st = self.st.borrow();
		let mut ends = None;
		for Selected { range, text, .. } in source {
			let m = st.nodes.get(&range.node)?;
			if kinds::md::source(m)?.get(range.from..range.to)? != text {
				return None;
			}
			let (from, to) = kinds::md::text_span(ui, m, range.from, range.to)?;
			ends = Some((ends.map_or(from, |(first, _)| first), to));
		}
		ends
	}

	/// Copies a message whole, as the hold menu's Copy row does.
	pub fn copy_held(&mut self, ui: &mut UiDocument, copy: HeldCopy) {
		let mut st = self.st.borrow_mut();
		match copy {
			HeldCopy::Act { id, act } => {
				view::commit_composition(&st, ui);
				view::queue_act(&mut st, &id, None, &act, stencil_ui::Modifiers::default());
				st.out.push(Output::Haptic(Haptic::Light));
			},
			HeldCopy::Text(text) => st.out.push(Output::Copy { text, node: None }),
		}
		st.dirty = true;
	}

	/// Opens the hold menu of message `held` on the next sync, lined up with
	/// the block `at` is in.
	pub fn hold_message(&mut self, held: &Held, at: NodeId) {
		let mut st = self.st.borrow_mut();
		hold::ask(&mut st, vec![held.id.clone()], at);
	}

	/// Shows code block `code` ([`code`]) full screen.
	pub fn open_code(&mut self, ui: &mut UiDocument, code: NodeId) {
		let Some(CodeAt { lang, code: text, run }) = hold::code_in(ui, code) else {
			return;
		};
		let content = Content::Code { title: String::new(), lang, text, href: None, run };
		let rc = std::rc::Rc::downgrade(&self.st);
		let mut st = self.st.borrow_mut();
		page::open(&rc, &mut st, ui, content);
		st.out.push(Output::Haptic(Haptic::Selection));
		st.dirty = true;
	}

	/// The code of block `code` ([`code`]).
	pub fn code_text(ui: &UiDocument, code: NodeId) -> Option<String> {
		hold::code_in(ui, code).map(|c| c.code)
	}
}

/// How message `node` copies whole. omp's action copies the one reply it is
/// on; an agent chat's sits on its turn's last reply and copies the whole turn,
/// so the replies before it use it too. A reply without an action copies its
/// own text once its turn is over.
fn copying(doc: &Document, node: &Node, user: bool, omp: bool) -> Option<HeldCopy> {
	if let Some(copy) = copy_act(doc, node) {
		return Some(copy);
	}
	if !user {
		let main = doc.get("main")?;
		let mut later = doc
			.children(main)
			.skip_while(|block| block.id() != node.id())
			.skip(1);
		let mut turn = None;
		let over = later.any(|block| match part::chat(block) {
			Some(Chat::Prompt) => true,
			Some(Chat::Reply) => {
				turn = copy_act(doc, block);
				turn.is_some()
			},
			_ => false,
		});
		if !over {
			return None;
		}
		if !omp && turn.is_some() {
			return turn;
		}
	}
	own_text(doc, node)
}

/// The text of message `node`, itself Markdown or holding some, without its
/// thoughts and tools.
fn own_text<'d>(doc: &'d Document, node: &'d Node) -> Option<HeldCopy> {
	let mut text = Vec::new();
	let mut take = |n: &'d Node| {
		if view::is_thought(n) || n.kind() == Kind::Tool {
			return false;
		}
		if n.kind() == Kind::Md {
			text.push(n.text().trim());
			return false;
		}
		true
	};
	if take(node) {
		hold::walk(doc, node, &mut take);
	}
	text.retain(|t| !t.is_empty());
	(!text.is_empty()).then(|| HeldCopy::Text(text.join("\n\n")))
}

/// The program's copy action on message `node`: the hold list's, else (an omp
/// before it, an agent chat) its toolbar's.
fn copy_act(doc: &Document, node: &Node) -> Option<HeldCopy> {
	if let Some((id, act)) = hold::copy_entry(node) {
		return Some(HeldCopy::Act { id, act });
	}
	let mut found = None;
	hold::walk(doc, node, &mut |n| {
		if found.is_some() || view::is_thought(n) {
			return false;
		}
		let p = Props(n.props());
		if matches!(p.str("role"), Some("omp.user.tool" | "omp.turn.copy"))
			&& let Some(act) = p.obj("actions").and_then(|a| a.str("click"))
			&& act.starts_with("copy")
		{
			found = Some(HeldCopy::Act { id: n.id().to_owned(), act: act.to_owned() });
		}
		true
	});
	found
}
