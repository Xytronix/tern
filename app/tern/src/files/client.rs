//! The window's side of file contents: [`Files`] keeps one link per host
//! (its daemon's file hub, or a hub in process when there is no daemon),
//! and the sync state of every file the window opened.
//!
//! The window's replica of a file (its rope, carets, undo) belongs to the
//! app; `Files` owns what keeps it in step with the hub: the OT client
//! (`stencil_textbuf::ot::Client`: the change in flight, the ones pending,
//! the version acknowledged) and whether the buffer matches the disk. The
//! app applies an edit to its replica at once and hands it to
//! [`Files::edit`]; everything the hub says arrives, after a wake, as
//! [`FileEvent`]s from [`Files::poll`], remote changes already transformed
//! over the window's pending ones so they apply to the replica as it is.
//!
//! A link that drops keeps editing: changes queue. When it is back, each
//! file resumes from the version the window last saw ([`Request::Resume`])
//! and re-sends what was not acknowledged; a link replaced by another (its
//! daemon restarted, a reattach) resumes the same way, and what the old one
//! still says is not heard. A hub that lost the buffer (it
//! restarted without a journal) opens the file afresh:
//! [`FileEvent::Reopened`] tells the app to keep its replica's text and,
//! when it held unsaved text the fresh one lacks, put it back on top
//! ([`super::diff::line_changes`]); nothing is overwritten silently. As the
//! hub may have the text of others, the window's goes back to the hub
//! instead ([`Files::keep`], [`Request::Recover`]), which weighs it against
//! what it holds. The app puts back only what a hub does not weigh, an older
//! one or a text too large for it, and only over a text without unsaved
//! changes ([`Files::puts_back`]). A document that had not loaded yet has
//! nothing to give back and is read again from the start.
//!
//! Save, revert and reopen wait until the window's own changes are
//! acknowledged, so the hub writes (or drops) exactly what the window has.
//!
//! What the window renamed ([`Files::moved`]) it tells the host's hub, again
//! after a dropped link until the hub answered; a document's path is the one
//! its hub last named ([`FileEvent::Moved`]). A hub too old to follow has the
//! file opened at its new path, the text put back over it as after a lost
//! buffer.
//!
//! A read of a file's bytes ([`Files::bytes`]) asks the hub for
//! [`READ_WINDOW`] at a time, the next once the last piece of the one before
//! came, and at most [`READS_IN_FLIGHT`] windows of a host's reads at once:
//! a hub sends what it is asked as fast as its disk reads it, and a host's
//! service ends a link whose replies queue past its budget (16 MiB), so a
//! large file read whole over a slow link took the link down.
//!
//! A binary document has no buffer at the hub: [`Files::watch`] follows its
//! file on disk instead ([`FileEvent::Watched`]), across dropped links, until
//! the document closes.
//!
//! [`Files::search`] finds text in a project on a host
//! ([`FileEvent::Found`] pieces); a window runs one search at a time.

use std::{
	collections::HashMap,
	ops::Range,
	path::{Path, PathBuf},
	sync::Arc,
};

use stencil_files::proto::path_string;
use stencil_textbuf::{ChangeSet, Rope, ot};
use stencil_thread::Wake;

#[cfg(native)]
use super::hub::{Access, Hub, Sink};
use super::wire::{
	DISK, Disk, DiskChange, Error, GitBases, HUB_BITS, LspDiagnostic, Meta, NOTE_PREFIX, REPLACE,
	ReplaceError, ReplaceTarget, Reply, Request, SaveFailure, Stat as WireStat,
};
use crate::{
	daemon::{
		client::Client,
		wire::{MOVED_LEVEL, RECOVER_LEVEL, SAVE_ANSWERS_LEVEL},
	},
	session::{file::FileRef, hosts::HostId},
};

/// What a link hands the window's [`Files`]: a hub reply, or news of the
/// link itself.
#[derive(Debug)]
pub enum Inbound {
	/// A reply of the host's hub.
	Reply(Reply),
	/// The link dropped; it is trying to come back (changes queue).
	Down,
	/// The link is back (after [`Inbound::Down`]).
	Up,
	/// The link is gone for good.
	Lost,
}

/// Where a link delivers what it hears (called on the link's thread).
pub type LinkSink = Arc<dyn Fn(Inbound) + Send + Sync>;

/// Who made a change the window receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
	/// This window (an acknowledgement).
	Local,
	/// Another window.
	Remote,
	/// The file on disk (a reload, a revert, a reopen).
	Disk,
	/// A project-wide replace applied to an open buffer (undoable in open
	/// editors).
	Replace,
}

/// What the hubs said, for the app to apply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileEvent {
	/// Document `doc` opened (`first`), or its metadata changed (loading
	/// finished, Save As moved it, it reopened in another encoding).
	Meta {
		/// The document ([`Files::open`]'s ticket).
		doc:     u64,
		/// Everything about the file.
		meta:    Meta,
		/// The hub's version of its text.
		version: u64,
		/// The text's size in bytes (the file's while it loads), for
		/// progress.
		size:    u64,
		/// The answer to the open: the text follows as `Chunk`s.
		first:   bool,
	},
	/// `doc`'s file is at another path now, its text and unsaved changes with
	/// it: renamed, or saved elsewhere, by any window.
	Moved {
		/// The document.
		doc: u64,
		/// The path, as the hub names it.
		to:  String,
	},
	/// A piece of `doc`'s text: it replaces the text from `offset` on (a
	/// load that restarted in another encoding sends offset 0 again).
	Chunk {
		/// The document.
		doc:    u64,
		/// Where it goes.
		offset: usize,
		/// The text (shares the in-process hub's leaves).
		text:   stencil_textbuf::Rope,
		/// How much of `total` is loaded.
		done:   u64,
		/// The size to load.
		total:  u64,
	},
	/// `doc`'s text is complete.
	Loaded {
		/// The document.
		doc: u64,
	},
	/// The hub lost `doc`'s buffer while the link was down and opened the
	/// file afresh; its text follows as `Chunk`s. The replica holds the
	/// user's text: keep it, and put it back over the fresh text when it
	/// was `dirty` and differs.
	Reopened {
		/// The document.
		doc:     u64,
		/// Everything about the file now.
		meta:    Meta,
		/// The fresh buffer's version.
		version: u64,
		/// Its size.
		size:    u64,
		/// The replica held text the disk did not: unsaved, or never sent.
		dirty:   bool,
	},
	/// A text from a lost buffer that its hub has another text for,
	/// neither known to be the newer one: this window's to keep, as a note of
	/// its own.
	Draft {
		/// Its file's host.
		host: HostId,
		/// The text.
		text: Rope,
	},
	/// A save that crossed a rename, of a file closed since, did not reach the
	/// renamed file. It is still at the old path.
	Uncarried {
		/// The renamed file's path, and why where known.
		error: Error,
	},
	/// What a file's window held of a lost buffer is settled with its hub
	/// ([`Files::keep`]), or the user dropped it before the hub had another
	/// text; what was asked meanwhile waits for [`Files::settled`].
	Returned {
		/// The document.
		doc:  u64,
		/// The buffer holds it (else it comes as a [`Self::Draft`], unless it was
		/// dropped).
		held: bool,
	},
	/// Bytes [`Files::bytes`] or [`Files::thumbnail`] asked for.
	Bytes {
		/// The request.
		ticket: u64,
		/// Where they sit in the file or preview PNG.
		offset: u64,
		/// The bytes.
		bytes:  bytes::Bytes,
		/// The whole file's or PNG's size.
		size:   u64,
		/// The last piece.
		last:   bool,
	},
	/// What [`Files::stat`] asked.
	Stat {
		/// The request.
		ticket: u64,
		/// The path, canonical when it exists.
		path:   String,
		/// Its metadata.
		stat:   Result<WireStat, Error>,
	},
	/// What the file of `doc`, a document [`Files::watch`] follows, is on
	/// disk now: when the watch starts (again, after a dropped link) and
	/// after every change the hub's watcher sees.
	Watched {
		/// The document.
		doc:  u64,
		/// Its file's metadata.
		stat: Result<WireStat, Error>,
	},
	/// `doc` changed: apply `changes` to the replica and map carets through
	/// them (they are already transformed over the window's pending
	/// changes). An acknowledgement of the window's own change (`ack`)
	/// carries no changes.
	Edited {
		/// The document.
		doc:     u64,
		/// The change to apply.
		changes: ChangeSet,
		/// Whose it is.
		origin:  Origin,
		/// It acknowledges the window's own change.
		ack:     bool,
	},
	/// `doc` was written.
	Saved {
		/// The document.
		doc:   u64,
		/// The file as written.
		disk:  Disk,
		/// The replica matches the disk (nothing changed since).
		clean: bool,
		/// The window's saves this answers, by the numbers [`Files::save`]
		/// gave them (none: another window's save, or a note's own).
		saves: Vec<u64>,
	},
	/// Saving `doc` failed.
	SaveFailed {
		/// The document.
		doc:     u64,
		/// Why.
		failure: SaveFailure,
		/// The window's saves that failed, by the numbers [`Files::save`]
		/// gave them (none: comparing the file with the disk failed, or a
		/// note's own save).
		saves:   Vec<u64>,
	},
	/// `doc`'s file changed outside: `Reloaded` after the `Edited` that
	/// brought the replica to the disk's text, `Modified` for the conflict
	/// bar, `Deleted` for the deleted bar, `Binary` when it holds binary
	/// content now or another buffer has its path (`doc` is closed: the file
	/// opens afresh; not `clean`, only this window has the text here).
	Changed {
		/// The document.
		doc:   u64,
		/// The file now.
		disk:  Option<Disk>,
		/// What happened.
		kind:  DiskChange,
		/// The replica matches the disk.
		clean: bool,
	},
	/// The hub will not take changes to `doc` (the host lets this window
	/// only view): the block goes read-only.
	Refused {
		/// The document.
		doc:    u64,
		/// Why.
		reason: String,
	},
	/// `doc`'s stored versions in its repository (`None`: none); `staged`
	/// answers this window's [`Files::stage`].
	Git {
		/// The document.
		doc:    u64,
		/// The index and `HEAD` versions.
		bases:  Option<GitBases>,
		/// A stage ran: staged, or why not.
		staged: Option<Result<(), String>>,
	},
	/// Files search `ticket` ([`Files::search`]) found since its last
	/// piece; `done` ends it.
	Found {
		/// The search.
		ticket: u64,
		/// The folder searched (`files`' paths are below it), as its host
		/// spells it.
		root:   String,
		/// The files, with their matching lines.
		files:  Vec<stencil_files::search::File>,
		/// The search ended.
		done:   bool,
		/// It ended at a bound: the files are the first ones found.
		capped: bool,
	},
	/// Summary of a project-wide replace (`Files::replace`).
	Replaced {
		/// The replace request ticket.
		ticket:               u64,
		/// Number of files modified.
		files_changed:        u32,
		/// Total matches replaced.
		replacements:         u32,
		/// Open buffers updated via OT edits.
		open_buffers_updated: u32,
		/// Any per-file errors.
		errors:               Vec<ReplaceError>,
	},
	/// Answer to a format request (`Files::format`).
	Formatted {
		/// The format request ticket.
		ticket:    u64,
		/// Formatted text (`None` on failure).
		text:      Option<String>,
		/// Formatter name.
		formatter: String,
		/// Error message on failure.
		error:     Option<String>,
	},
	/// Ranked workspace symbols (`Files::workspace_symbols`).
	WorkspaceSymbols {
		/// The workspace symbols request ticket.
		ticket:  u64,
		/// Project root directory.
		root:    String,
		/// Matching symbols, best first.
		symbols: Vec<stencil_files::symbols::WorkspaceSymbol>,
		/// Indexing finished.
		done:    bool,
	},
	/// Request `ticket` failed (an open: the document is gone).
	Failed {
		/// The request.
		ticket: u64,
		/// Why ([`Error::Binary`]: read it with [`Files::bytes`]).
		error:  Error,
	},
	/// Answer to [`Files::lsp_request`] `ticket`.
	LspResponse {
		/// The request ticket.
		ticket:       u64,
		/// Whether the request succeeded.
		ok:           bool,
		/// JSON payload (or error message string when `!ok`).
		payload_json: String,
	},
	/// Answer to a read-only query by path.
	LspQueryResponse {
		/// The request ticket.
		ticket:       u64,
		/// Whether the request succeeded.
		ok:           bool,
		/// JSON result or an encoded error string.
		payload_json: String,
	},
	/// Diagnostics published by a language server for open document `doc`.
	LspDiagnostics {
		/// The document.
		doc:         u64,
		/// Diagnostics with UTF-8 byte ranges.
		diagnostics: Vec<LspDiagnostic>,
	},
	/// A disconnected host's reported server states are no longer current.
	LspDisconnected {
		/// The host whose link went away.
		host: HostId,
	},
	/// Language server lifecycle status for an open document on its owning host.
	LspStatus {
		/// The client document resolved from (host, hub handle).
		doc:          u64,
		/// Server registry name.
		server:       String,
		/// Language ID.
		language:     String,
		/// Workspace root path string.
		workspace:    String,
		/// Server status.
		status:       stencil_lsp::ServerStatus,
		/// Negotiated capabilities once ready.
		capabilities: Option<stencil_lsp::types::ServerCapabilities>,
	},
}

/// How a host's hub is reached.
enum Link {
	/// Its daemon.
	Daemon {
		/// What its news carries ([`Files::poll`] hears only the host's
		/// current link).
		id:     u64,
		/// The daemon connection.
		client: Client,
		/// Connected now.
		up:     bool,
	},
	/// A hub in this process (shared by its windows).
	#[cfg(native)]
	Hub {
		/// What its news carries, as a daemon link's.
		id:   u64,
		/// The hub.
		hub:  Arc<Hub>,
		/// This window's connection to it.
		conn: u64,
	},
}

#[cfg(native)]
impl Drop for Link {
	fn drop(&mut self) {
		if let Self::Hub { hub, conn, .. } = self {
			hub.leave(*conn);
		}
	}
}

impl Link {
	/// Sends `request` (dropped while the link is down: opens and documents
	/// are replayed or resumed when it is back, reads fail instead:
	/// [`Files::fail_reads`]).
	fn send(&self, request: Request) {
		match self {
			Self::Daemon { client, up: true, .. } => client.file(request),
			Self::Daemon { up: false, .. } => {},
			#[cfg(native)]
			Self::Hub { hub, conn, .. } => hub.request(*conn, request),
		}
	}

	/// What its news carries.
	const fn id(&self) -> u64 {
		match self {
			Self::Daemon { id, .. } => *id,
			#[cfg(native)]
			Self::Hub { id, .. } => *id,
		}
	}

	/// Whether its hub says which save it answers, keeps the text other
	/// windows show and takes any file's text back ([`SAVE_ANSWERS_LEVEL`]).
	fn answers_saves(&self) -> bool {
		match self {
			Self::Daemon { client, .. } => client.level() >= SAVE_ANSWERS_LEVEL,
			#[cfg(native)]
			Self::Hub { .. } => true,
		}
	}

	/// Whether its hub has buffers follow a rename ([`Request::Moved`]).
	fn follows(&self) -> bool {
		match self {
			Self::Daemon { client, .. } => client.level() >= MOVED_LEVEL,
			#[cfg(native)]
			Self::Hub { .. } => true,
		}
	}

	/// Whether its hub takes back a note's text, or another file's
	/// ([`Request::Recover`]).
	fn recovers(&self, note: bool) -> bool {
		if !note {
			return self.answers_saves();
		}
		match self {
			Self::Daemon { client, .. } => client.level() >= RECOVER_LEVEL,
			#[cfg(native)]
			Self::Hub { .. } => true,
		}
	}

	/// Whether requests go through now.
	const fn up(&self) -> bool {
		match self {
			Self::Daemon { up, .. } => *up,
			#[cfg(native)]
			Self::Hub { .. } => true,
		}
	}
}

/// A request waiting for its answer.
enum Ticket {
	/// Opening document (same id).
	Open,
	/// Resuming document `doc`.
	Resume(u64),
	/// Giving `doc` back the text it had of the lost buffer `handle`, as
	/// this replica of it ([`Lost`]).
	Recover(u64, u64, u64),
	/// Whether an older hub's Save As, save `.1` of document `.0`, is what
	/// wrote the file at this path, left like this.
	Confirm(u64, u64, String, Disk),
	/// Bytes of a file on a host, asked a window at a time.
	Bytes(Reading),
	/// A preview PNG on a host and how many bytes have been accepted.
	Thumbnail(HostId, u64),
	/// A stat of a path on a host.
	Stat(HostId),
	/// A binary document's file followed on a host ([`Files::watch`]), by
	/// the path the hub is asked, and the one it last named.
	Watch(HostId, String, Option<String>),
	/// A project search on a host ([`Files::search`]).
	Search(HostId),
	/// An LSP code-intelligence request on a host ([`Files::lsp_request`]).
	Lsp(HostId),
	LspQuery(HostId),
	/// A project replace on a host ([`Files::replace`]).
	Replace(HostId),
	/// A format request on a host ([`Files::format`]).
	Format(HostId),
	/// A workspace symbol query on a host ([`Files::workspace_symbols`]).
	WorkspaceSymbols(HostId),
}

impl Ticket {
	/// The host of a one-off read (bytes or a stat): not sent again when its
	/// link comes back, so failed when it drops.
	const fn read_on(&self) -> Option<HostId> {
		match self {
			Self::Bytes(Reading { host, .. })
			| Self::Thumbnail(host, _)
			| Self::Stat(host)
			| Self::Search(host)
			| Self::Lsp(host)
			| Self::LspQuery(host)
			| Self::Replace(host)
			| Self::Format(host)
			| Self::WorkspaceSymbols(host) => Some(*host),
			Self::Open | Self::Resume(_) | Self::Recover(..) | Self::Confirm(..) | Self::Watch(..) => {
				None
			},
		}
	}
}

/// The most a read of bytes ([`Files::bytes`]) asks a hub for at once.
pub(super) const READ_WINDOW: u64 = 4 << 20;
/// The most windows of bytes asked of one host's hub and not all come yet:
/// with every other reply, well inside the budget past which its service
/// drops the link.
const READS_IN_FLIGHT: usize = 2;

/// A read of a file's bytes ([`Ticket::Bytes`]).
struct Reading {
	/// The host.
	host:   HostId,
	/// The file, as the hub is asked.
	path:   String,
	/// The first byte not asked for yet.
	next:   u64,
	/// The end of the bytes wanted (clamped by the hub to the file's size).
	end:    u64,
	/// A window was asked for and its last piece has not come.
	asking: bool,
}

/// A request held until the window's own changes are acknowledged.
enum Held {
	/// Save (As).
	Save {
		/// Its number.
		save:        u64,
		/// Save As.
		to:          Option<String>,
		/// Overwrite this disk content.
		over:        Option<u64>,
		/// Create missing parent directories.
		create_dirs: bool,
		/// It waited past a check of [`Files::give_up`].
		late:        bool,
	},
	/// Revert.
	Revert {
		/// The window leaves the file ([`Files::discard`]).
		leaving: bool,
	},
	/// Reopen in an encoding.
	Reopen(String),
	/// Let go of the buffer (after the window's last changes reached it).
	Close,
}

impl Held {
	/// The number of the save it is, if one.
	const fn save(&self) -> Option<u64> {
		match self {
			Self::Save { save, .. } => Some(*save),
			_ => None,
		}
	}
}

/// A save sent and not answered yet.
struct Sent {
	/// Its number.
	save:    u64,
	/// The version it was asked at.
	version: u64,
	/// Save As: where to.
	to:      Option<String>,
	/// It waited to be sent for so long that the next check of
	/// [`Files::give_up`] may come right after: that one passes.
	late:    bool,
}

/// The error of what a host's lost link left unanswered.
fn link_down() -> Error {
	Error::Io(stencil_i18n::tr!("cli.files_client.the_host_s_link_is_down").into_owned())
}

/// The error of a save not known to be written.
fn unconfirmed() -> Error {
	Error::Io(stencil_i18n::tr!("cli.files_client.the_save_was_not_confirmed").into_owned())
}

/// The largest text given back to a hub whole ([`Request::Recover`]), well
/// inside what one frame may carry; a larger one's own changes go as edits.
const MAX_RECOVER: usize = 64 << 20;

/// Lost buffers whose text is kept per note, for hubs that fail one after
/// the other.
const MAX_LOST: usize = 8;

/// Renames kept per window for hubs that have not answered.
const MAX_RENAMES: usize = 256;

/// A rename this window made that its host's hub has not answered.
struct Rename {
	/// The request.
	id:   u64,
	/// The host.
	host: HostId,
	/// The old path.
	from: String,
	/// The new one.
	to:   String,
	/// It was sent once: what is at the old path may be another file by now.
	sent: bool,
}

/// Whether `path` is a Windows one: only there a backslash separates.
fn is_windows(path: &str) -> bool {
	path.as_bytes().get(1) == Some(&b':') || path.starts_with(r"\\")
}

/// Whether `a` and `b` are one path, whichever way a Windows one separates.
pub fn same_path(a: &str, b: &str) -> bool {
	a == b || is_windows(a) && is_windows(b) && a.replace('\\', "/") == b.replace('\\', "/")
}

/// Where `path` is once `from`, itself or a folder holding it, is `to`.
/// Windows separates with either slash and does not tell case apart.
fn renamed(path: &str, from: &str, to: &str) -> Option<String> {
	let windows = is_windows(path) && is_windows(from);
	let (head, rest) = path.split_at_checked(from.len())?;
	let same = if windows {
		let slashed = |s: &str| s.replace('\\', "/");
		slashed(head).eq_ignore_ascii_case(&slashed(from))
	} else {
		head == from
	};
	(same && (rest.is_empty() || rest.starts_with('/') || windows && rest.starts_with('\\')))
		.then(|| format!("{to}{rest}"))
}

/// A text that was not on disk, as far as this window knew, when the
/// buffer it came from was lost: kept until a hub took it back.
struct Lost {
	/// The text (`None` until the app hands it over: [`Files::keep`]).
	text:    Option<Rope>,
	/// [`Doc::base`] then.
	base:    Option<Disk>,
	/// The handle the buffer had.
	handle:  u64,
	/// The replica id the window had in it.
	replica: u64,
	/// The last version of it the window saw.
	version: u64,
	/// The text holds changes that hub never acknowledged.
	pending: bool,
	/// Some of its unsaved changes are this window's ([`Doc::typed`]).
	typed:   bool,
	/// The hub linked now was given it.
	given:   bool,
}

/// One open document's sync state.
struct Doc {
	/// Its host.
	host:     HostId,
	/// Its path (canonical once the hub answered).
	path:     String,
	/// The hub's handle (`None` until the open is answered).
	handle:   Option<u64>,
	/// The window's replica id at the hub.
	replica:  u64,
	/// Pending, in flight, acknowledged.
	sync:     ot::Client,
	/// The hub version that matched the disk.
	clean:    Option<u64>,
	/// The version with this window's last change the hub has, or with the
	/// text it gave back (`None`: neither since it opened).
	own:      Option<u64>,
	/// The disk state the replica grew from (`None`: not known, or the disk
	/// changed under it).
	base:     Option<Disk>,
	/// The file the text put back over it did not grow from, which its hub
	/// takes for its base: a save asks first ([`Files::outgrown`]).
	behind:   Option<Disk>,
	/// The replica holds the whole text.
	loaded:   bool,
	/// What the hub last said of the loaded buffer, its version and size: a
	/// text sent whole once more after it starts from there.
	latest:   Option<(Meta, u64, u64)>,
	/// Its file was renamed after the open under way was asked.
	astray:   bool,
	/// The new path it was resumed by, until its hub names another: a hub
	/// whose buffer is there already says nothing of it.
	asked:    Option<String>,
	/// Texts to give back to its hub, oldest first.
	lost:     Vec<Lost>,
	/// The hub it was read again from, as its handles name it: the copy was
	/// out of step, so which text of the buffer it held is not known.
	was:      u64,
	/// Asked to create the file when missing.
	create:   bool,
	/// The size loading, for progress.
	total:    u64,
	/// The saves sent and not answered yet.
	saves:    Vec<Sent>,
	/// Requests waiting for the window's changes to be acknowledged.
	held:     Vec<Held>,
	/// It was read again and the app has not put its text back yet
	/// ([`Files::settled`]): what is held waits for that too.
	settling: bool,
	/// A resume is answered by this ticket.
	resuming: Option<u64>,
	/// The hub refused its changes.
	refused:  bool,
	/// The window asks before its unsaved text goes ([`Files::set_asks`]).
	asks:     bool,
	/// The user gave up the unsaved text ([`Files::discard`]), and nothing
	/// changed since: the window does not ask about it once more.
	given_up: bool,
	/// What its hub knows of that (`None`: maybe not what it was last told).
	told:     Option<bool>,
	/// Its open waits for the window's copy of the file that is closing
	/// ([`Files::letting_go`]).
	waiting:  bool,
}

/// The window's file contents on every host (see the [module docs](self)).
pub struct Files {
	/// Links by host.
	links:      HashMap<HostId, Link>,
	/// What the links heard: the host, the link's id, the news.
	inbox:      flume::Receiver<(HostId, u64, Inbound)>,
	/// The sending end the links push into.
	outbox:     flume::Sender<(HostId, u64, Inbound)>,
	/// Wakes the window when an in-process hub answers.
	wake:       stencil_thread::Later,
	/// Documents by id.
	docs:       HashMap<u64, Doc>,
	/// Documents by host and hub handle.
	by_handle:  HashMap<(HostId, u64), u64>,
	/// Requests in flight by id.
	tickets:    HashMap<u64, Ticket>,
	/// The next ticket.
	next:       u64,
	/// Events not drained yet.
	events:     Vec<FileEvent>,
	/// Note deletions waiting for their host's link.
	deletions:  Vec<(HostId, String)>,
	/// Renames not answered yet, in order.
	renames:    Vec<Rename>,
	/// The paths documents and watches had before renames made with their
	/// link down, by id: a hub too old to follow renames is asked by those.
	before:     HashMap<u64, String>,
	/// Makes this window's renames its own at any hub ([`Request::Moved`]).
	seed:       u64,
	/// Preferences this window has supplied, replayed before documents resume.
	lsp_config: Option<stencil_lsp::LspConfig>,
}

impl std::fmt::Debug for Files {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Files")
			.field("docs", &self.docs.len())
			.finish_non_exhaustive()
	}
}

impl Default for Files {
	fn default() -> Self {
		Self::new()
	}
}

impl Files {
	/// No links, no documents.
	pub fn new() -> Self {
		let (outbox, inbox) = flume::unbounded();
		Self {
			links: HashMap::new(),
			inbox,
			outbox,
			wake: stencil_thread::Later::default(),
			docs: HashMap::new(),
			by_handle: HashMap::new(),
			tickets: HashMap::new(),
			next: 1,
			events: Vec::new(),
			deletions: Vec::new(),
			renames: Vec::new(),
			before: HashMap::new(),
			seed: crate::canvas::client::client_id(),
			lsp_config: None,
		}
	}

	/// How an in-process hub wakes the window (daemon links wake it
	/// themselves).
	pub fn set_wake(&self, wake: Wake) {
		self.wake.set(wake);
	}

	/// Host `host`'s files go through its daemon `client`, in place of any
	/// link it had (ended as [`Self::disconnect`] ends one); documents
	/// already open there resume.
	pub fn connect(&mut self, host: HostId, client: &Client) {
		self.disconnect(host);
		let (id, outbox) = (self.ticket(), self.outbox.clone());
		client.set_files(Some(Arc::new(move |inbound| {
			outbox.send((host, id, inbound)).ok();
		})));
		self
			.links
			.insert(host, Link::Daemon { id, client: client.clone(), up: true });
		self.resume(host);
	}

	/// Host `host`'s files go through `hub`, a hub in this process (one per
	/// process, shared by its windows: [`Hub::start`]), in place of any link
	/// it had; documents already open there resume.
	#[cfg(native)]
	pub fn in_process(&mut self, host: HostId, hub: &Arc<Hub>) {
		self.disconnect(host);
		let (id, outbox, wake) = (self.ticket(), self.outbox.clone(), self.wake.clone());
		let conn = hub.attach(
			Access::Edit,
			Sink::Values(Arc::new(move |reply| {
				outbox.send((host, id, Inbound::Reply(reply))).ok();
				Wake::Later(wake.clone()).wake();
			})),
		);
		self
			.links
			.insert(host, Link::Hub { id, hub: Arc::clone(hub), conn });
		self.resume(host);
	}

	/// Makes in-process hubs write what is not on disk yet ([`Hub::flush`]:
	/// notes saved, other unsaved text journaled) before the process quits;
	/// a daemon's hub outlives the window and writes by itself.
	#[cfg(native)]
	pub fn flush(&self) {
		for link in self.links.values() {
			if let Link::Hub { hub, .. } = link
				&& let Err(error) = hub.flush()
			{
				tracing::error!(error = %error, "cannot write every open file before quitting");
			}
		}
	}

	/// Host `host` is gone (removed, or its daemon lost): its documents
	/// stay, their changes queued, until it connects again; what its link
	/// still says is not heard.
	pub fn disconnect(&mut self, host: HostId) {
		if let Some(link) = self.links.remove(&host) {
			match &link {
				Link::Daemon { client, .. } => client.set_files(None),
				#[cfg(native)]
				Link::Hub { .. } => {},
			}
			self.events.push(FileEvent::LspDisconnected { host });
		}
		self.fail_reads(host, "the host is not connected");
		self.fail_sent(host);
	}

	/// Fails `host`'s reads in flight (bytes, stats) with `why`: its link
	/// dropped them, and unlike opens they are not sent again, so their
	/// askers would wait forever.
	fn fail_reads(&mut self, host: HostId, why: &str) {
		let lost: Vec<u64> = self
			.tickets
			.iter()
			.filter(|(_, t)| t.read_on() == Some(host))
			.map(|(&id, _)| id)
			.collect();
		for ticket in lost {
			self.fail(ticket, Error::Io(why.to_owned()));
		}
	}

	/// Fails the saves sent to `host`: its link went and their answers with
	/// it, so whether they were written is not known.
	fn fail_sent(&mut self, host: HostId) {
		let docs: Vec<u64> = self
			.docs
			.iter()
			.filter(|(_, d)| d.host == host && !d.saves.is_empty())
			.map(|(&id, _)| id)
			.collect();
		for doc in docs {
			self.fail_saves(doc, false, link_down());
		}
	}

	/// Fails `doc`'s saves not answered yet with `error`, as no answer can
	/// come any more; with `held`, those not sent too.
	fn fail_saves(&mut self, doc: u64, held: bool, error: Error) {
		self
			.tickets
			.retain(|_, t| !matches!(t, Ticket::Confirm(d, ..) if *d == doc));
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let mut saves: Vec<u64> = d.saves.drain(..).map(|sent| sent.save).collect();
		if held {
			saves.extend(d.held.iter().filter_map(Held::save));
			d.held.retain(|h| h.save().is_none());
		}
		if !saves.is_empty() {
			self.save_failed(doc, error, saves);
		}
	}

	/// Tells the window that `saves` of `doc` failed with `error`.
	fn save_failed(&mut self, doc: u64, error: Error, saves: Vec<u64>) {
		let failure = SaveFailure::Error(error);
		self
			.events
			.push(FileEvent::SaveFailed { doc, failure, saves });
	}

	/// A new ticket.
	const fn ticket(&mut self) -> u64 {
		let ticket = self.next;
		self.next += 1;
		ticket
	}

	/// Opens `file` as text (`create`: a missing file opens as a new, empty
	/// buffer). The ticket names the document from now on; its
	/// [`FileEvent::Meta`] and `Chunk`s follow, or [`FileEvent::Failed`].
	pub fn open(&mut self, file: &FileRef, create: bool) -> u64 {
		let doc = self.ticket();
		let path = path_string(&file.path);
		self.docs.insert(doc, Doc {
			host: file.host,
			path,
			handle: None,
			replica: 0,
			sync: ot::Client::new(0),
			clean: None,
			own: None,
			base: None,
			behind: None,
			loaded: false,
			latest: None,
			astray: false,
			asked: None,
			lost: Vec::new(),
			was: 0,
			create,
			total: 0,
			saves: Vec::new(),
			held: Vec::new(),
			settling: false,
			resuming: None,
			refused: false,
			asks: true,
			given_up: false,
			told: None,
			waiting: false,
		});
		self.tickets.insert(doc, Ticket::Open);
		self.ask_open(doc);
		doc
	}

	/// Whether requests to host `host`'s hub go through now: it is linked
	/// and its link is up (a read asked otherwise fails at once).
	pub fn reaches(&self, host: HostId) -> bool {
		self.links.get(&host).is_some_and(Link::up)
	}

	/// Reads bytes `range` of `file` (binary files, images): the answer
	/// comes as [`FileEvent::Bytes`] pieces of at most 1 MiB, asked a
	/// window at a time (see the module docs).
	pub fn bytes(&mut self, file: &FileRef, range: Range<u64>) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(
			ticket,
			Ticket::Bytes(Reading {
				host:   file.host,
				path:   path_string(&file.path),
				next:   range.start,
				end:    range.end.max(range.start),
				asking: false,
			}),
		);
		self.ask_reads(file.host);
		ticket
	}

	/// Stops read `ticket` ([`Self::bytes`]): no more of it is asked for,
	/// and what still comes of the window in flight is dropped.
	pub fn cancel_bytes(&mut self, ticket: u64) {
		if let Some(Ticket::Bytes(reading)) = self.tickets.get(&ticket) {
			let host = reading.host;
			self.tickets.remove(&ticket);
			self.ask_reads(host);
		}
	}

	/// Asks `host`'s hub for the next window of its reads waiting, oldest
	/// first, while fewer than [`READS_IN_FLIGHT`] are on their way.
	fn ask_reads(&mut self, host: HostId) {
		loop {
			let mut asking = 0;
			let mut waiting: Option<u64> = None;
			for (&ticket, t) in &self.tickets {
				if let Ticket::Bytes(reading) = t
					&& reading.host == host
				{
					if reading.asking {
						asking += 1;
					} else if waiting.is_none_or(|w| ticket < w) {
						waiting = Some(ticket);
					}
				}
			}
			let Some(ticket) = waiting.filter(|_| asking < READS_IN_FLIGHT) else {
				return;
			};
			let Some(Ticket::Bytes(reading)) = self.tickets.get_mut(&ticket) else {
				return;
			};
			let len = reading.end.saturating_sub(reading.next).min(READ_WINDOW);
			let request =
				Request::Bytes { id: ticket, path: reading.path.clone(), offset: reading.next, len };
			reading.next += len;
			reading.asking = true;
			// A link that is down fails the read, which then waits no more.
			self.ask(host, ticket, request);
		}
	}

	/// Asks the owning host for `file`'s preview PNG, never its source
	/// bytes. An older daemon would ignore the request, so fail it locally.
	pub fn thumbnail(&mut self, file: &FileRef) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Thumbnail(file.host, 0));
		if let Some(Link::Daemon { client, .. }) = self.links.get(&file.host)
			&& client.level() < crate::daemon::wire::THUMBNAIL_LEVEL
		{
			self.fail(ticket, Error::Io(String::from("the host does not support thumbnails")));
		} else {
			self.ask(file.host, ticket, Request::Thumbnail {
				id:   ticket,
				path: path_string(&file.path),
			});
		}
		ticket
	}

	/// What `file` is: [`FileEvent::Stat`].
	pub fn stat(&mut self, file: &FileRef) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Stat(file.host));
		let path = path_string(&file.path);
		self.ask(file.host, ticket, Request::Stat { id: ticket, path });
		ticket
	}

	/// Follows binary document `doc`'s `file` on disk (the hub refused it as
	/// text, [`Error::Binary`], and keeps no buffer for it):
	/// [`FileEvent::Watched`] now and after every change, until `doc`
	/// closes ([`Self::close`]).
	pub fn watch(&mut self, doc: u64, file: &FileRef) {
		if self.tickets.contains_key(&doc) {
			return;
		}
		let path = path_string(&file.path);
		// Without a link now, its next one sends it ([`Self::resume`]).
		if let Some(link) = self.links.get(&file.host) {
			link.send(Request::Watch { id: doc, path: path.clone() });
		}
		self
			.tickets
			.insert(doc, Ticket::Watch(file.host, path, None));
	}

	/// Finds `query` in the files of the project holding `dir` on `host`
	/// using default [`stencil_files::search::SearchOptions`].
	pub fn search(&mut self, host: HostId, dir: &Path, query: &str) -> u64 {
		self.search_with_options(host, dir, query, stencil_files::search::SearchOptions::default())
	}

	/// Finds `query` in the files of the project holding `dir` on `host`
	/// with explicit `options`.
	pub fn search_with_options(
		&mut self,
		host: HostId,
		dir: &Path,
		query: &str,
		options: stencil_files::search::SearchOptions,
	) -> u64 {
		let before: Vec<u64> = self
			.tickets
			.iter()
			.filter(|(_, t)| matches!(t, Ticket::Search(_)))
			.map(|(&id, _)| id)
			.collect();
		for ticket in before {
			self.end_search(ticket);
		}
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Search(host));
		if let Some(Link::Daemon { client, .. }) = self.links.get(&host)
			&& !client.runs_search()
		{
			let why = "the host runs an older Tern that cannot search; update it";
			self.fail(ticket, Error::Io(String::from(why)));
			return ticket;
		}
		let request =
			Request::Search { id: ticket, dir: path_string(dir), query: query.to_owned(), options };
		self.ask(host, ticket, request);
		ticket
	}

	/// Stops search `ticket` ([`Self::search`]); nothing more is heard of
	/// it.
	pub fn end_search(&mut self, ticket: u64) {
		let Some(Ticket::Search(host)) = self.tickets.get(&ticket) else {
			return;
		};
		if let Some(link) = self.links.get(host) {
			link.send(Request::EndSearch { id: ticket });
		}
		self.tickets.remove(&ticket);
	}

	/// The effective configuration sent to host hubs, including user command
	/// overrides.
	pub fn lsp_config(&self) -> Option<&stencil_lsp::LspConfig> {
		self.lsp_config.as_ref()
	}

	/// Pushes `config` to every linked host's file hub (if it differs from the
	/// last pushed config).
	pub fn set_lsp_config(&mut self, config: stencil_lsp::LspConfig) {
		if self.lsp_config.as_ref() != Some(&config) {
			for link in self.links.values().filter(|link| link.up()) {
				link.send(Request::LspConfig { config: config.clone() });
			}
			self.lsp_config = Some(config);
		}
	}

	/// Whether position-based requests will see the same text as the local
	/// editor.
	pub fn lsp_synced(&self, doc: u64) -> bool {
		self.docs.get(&doc).is_some_and(|d| {
			d.handle.is_some()
				&& d.resuming.is_none()
				&& d.sync.is_synced()
				&& self.links.get(&d.host).is_some_and(Link::up)
		})
	}

	/// Sends an LSP code-intelligence request for open document `doc`.
	/// Returns `None` if `doc` is not yet bound to a hub handle.
	pub fn lsp_request(
		&mut self,
		doc: u64,
		method: impl Into<String>,
		params_json: impl Into<String>,
	) -> Option<u64> {
		let d = self.docs.get(&doc)?;
		let handle = d.handle?;
		let host = d.host;
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Lsp(host));
		self.ask(host, ticket, Request::LspRequest {
			id: ticket,
			handle,
			path: None,
			method: method.into(),
			params_json: params_json.into(),
		});
		Some(ticket)
	}

	/// Sends a host-wide LSP request (e.g. `restart` or `applyWorkspaceEdit`)
	/// without requiring a specific document handle.
	pub fn lsp_host_request(
		&mut self,
		host: HostId,
		method: impl Into<String>,
		params_json: impl Into<String>,
	) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Lsp(host));
		self.ask(host, ticket, Request::LspRequest {
			id:          ticket,
			handle:      0,
			path:        None,
			method:      method.into(),
			params_json: params_json.into(),
		});
		ticket
	}

	/// Queries a host file without opening an editor for it.
	pub fn lsp_query(
		&mut self,
		host: HostId,
		path: String,
		method: &str,
		params_json: String,
	) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::LspQuery(host));
		self.ask(host, ticket, Request::LspRequest {
			id: ticket,
			handle: 0,
			path: Some(path),
			method: method.to_owned(),
			params_json,
		});
		ticket
	}

	/// Cancels an in-flight LSP request `ticket`.
	pub fn lsp_cancel(&mut self, ticket: u64) {
		if let Some(Ticket::Lsp(host) | Ticket::LspQuery(host)) = self.tickets.remove(&ticket)
			&& let Some(link) = self.links.get(&host)
		{
			link.send(Request::LspCancel { id: ticket });
		}
	}

	/// Replaces matches of `query` with `replacement` in `dir`'s project on
	/// `host` (open buffers updated via OT edits; unopened files written
	/// atomically).
	pub fn replace(
		&mut self,
		host: HostId,
		dir: &Path,
		query: &str,
		replacement: &str,
		options: stencil_files::search::SearchOptions,
		targets: Vec<ReplaceTarget>,
	) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Replace(host));
		let request = Request::Replace {
			id: ticket,
			dir: path_string(dir),
			query: query.to_owned(),
			replacement: replacement.to_owned(),
			options,
			targets,
		};
		self.ask(host, ticket, request);
		ticket
	}

	/// Formats `text` (or its selected byte range) on `host` using the
	/// formatter configured or detected for `path`.
	pub fn format(
		&mut self,
		host: HostId,
		path: &Path,
		text: String,
		selection: Option<Range<usize>>,
		command: Option<String>,
	) -> u64 {
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::Format(host));
		let request =
			Request::Format { id: ticket, path: path_string(path), text, selection, command };
		self.ask(host, ticket, request);
		ticket
	}

	/// Searches workspace symbols in `dir`'s project on `host`.
	pub fn workspace_symbols(&mut self, host: HostId, dir: &Path, query: &str, limit: u32) -> u64 {
		let before: Vec<u64> = self
			.tickets
			.iter()
			.filter(|(_, t)| matches!(t, Ticket::WorkspaceSymbols(_)))
			.map(|(&id, _)| id)
			.collect();
		for ticket in before {
			self.end_workspace_symbols(ticket);
		}
		let ticket = self.ticket();
		self.tickets.insert(ticket, Ticket::WorkspaceSymbols(host));
		let request = Request::WorkspaceSymbols {
			id: ticket,
			dir: path_string(dir),
			query: query.to_owned(),
			limit,
		};
		self.ask(host, ticket, request);
		ticket
	}

	/// Cancels workspace symbol query `ticket`.
	pub fn end_workspace_symbols(&mut self, ticket: u64) {
		let Some(Ticket::WorkspaceSymbols(host)) = self.tickets.get(&ticket) else {
			return;
		};
		if let Some(link) = self.links.get(host) {
			link.send(Request::EndWorkspaceSymbols { id: ticket });
		}
		self.tickets.remove(&ticket);
	}

	/// Sends `request` (answered by `ticket`) to `host`'s hub, or fails
	/// the ticket when the host has no link, or when it is a read and the
	/// link is down (a read is not sent again when it is back).
	fn ask(&mut self, host: HostId, ticket: u64, request: Request) {
		let read = self
			.tickets
			.get(&ticket)
			.is_some_and(|t| t.read_on().is_some());
		match self.links.get(&host) {
			Some(link) if link.up() || !read => link.send(request),
			Some(_) => self.fail(
				ticket,
				Error::Io(stencil_i18n::tr!("cli.files_client.the_host_s_link_is_down").into_owned()),
			),
			None => self.fail(
				ticket,
				Error::Io(stencil_i18n::tr!("cli.files_client.the_host_is_not_connected").into_owned()),
			),
		}
	}

	/// Ends request `ticket` with `error`.
	fn fail(&mut self, ticket: u64, error: Error) {
		let what = self.tickets.remove(&ticket);
		if matches!(what, Some(Ticket::LspQuery(_))) {
			self.events.push(FileEvent::LspQueryResponse {
				ticket,
				ok: false,
				payload_json: r#""disconnected: the host is not connected""#.to_owned(),
			});
			return;
		}
		if matches!(what, Some(Ticket::Open)) {
			self.fail_saves(ticket, true, error.clone());
			self.forget(ticket);
		}
		self.events.push(FileEvent::Failed { ticket, error });
		if matches!(what, Some(Ticket::Thumbnail(..))) {
			// A disconnected or older host never sends a reply to wake the
			// Files subscriber that delivers this thumbnail's callback.
			Wake::Later(self.wake.clone()).wake();
		}
	}

	/// Drops document `doc`'s state. The same file opened again meanwhile is
	/// asked for once nothing of this one is in its way.
	fn forget(&mut self, doc: u64) {
		if let Some(d) = self.docs.remove(&doc)
			&& let Some(handle) = d.handle
		{
			self.unname(d.host, handle, doc);
		}
		let waiting: Vec<u64> = self
			.docs
			.iter()
			.filter(|(_, d)| d.waiting)
			.map(|(&id, _)| id)
			.collect();
		for doc in waiting {
			self.ask_open(doc);
		}
	}

	/// `handle` names `doc` no more; another document may have it by now.
	fn unname(&mut self, host: HostId, handle: u64, doc: u64) {
		if self.by_handle.get(&(host, handle)) == Some(&doc) {
			self.by_handle.remove(&(host, handle));
		}
	}

	/// Whether the window still has to let go of a closed copy of `doc`'s file.
	/// The hub tells the copies of one connection apart by their order alone:
	/// it would take what is typed in `doc` for the closed one's.
	fn letting_go(&self, doc: u64) -> bool {
		self.docs.get(&doc).is_some_and(|d| {
			self.links.get(&d.host).is_some_and(Link::answers_saves)
				&& self.docs.iter().any(|(&id, other)| {
					id != doc
						&& other.host == d.host
						&& other.handle.is_some()
						&& other.closing()
						&& same_path(&other.path, &d.path)
				})
		})
	}

	/// The window changed `doc`'s replica by `changes` (against the text
	/// before them): they go to the hub.
	pub fn edit(&mut self, doc: u64, changes: &ChangeSet) {
		let _span = tracing::trace_span!("file_client_edit", id = doc).entered();
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		d.sync.local(changes);
		self.pump(doc);
		self.changed(doc);
	}

	/// `doc`'s text is not the one the user gave up any more.
	fn changed(&mut self, doc: u64) {
		if let Some(d) = self.docs.get_mut(&doc)
			&& std::mem::take(&mut d.given_up)
		{
			self.tell_asks(doc);
		}
	}

	/// Whether the window asks its user before `doc`'s unsaved text goes: a file
	/// block shows it. A board asks nothing, so it holds no text given up
	/// elsewhere.
	pub fn set_asks(&mut self, doc: u64, asks: bool) {
		if let Some(d) = self.docs.get_mut(&doc)
			&& d.asks != asks
		{
			d.asks = asks;
			d.given_up &= !asks;
			self.tell_asks(doc);
		}
	}

	/// Tells `doc`'s hub whether the window asks about it, unless it knows.
	fn tell_asks(&mut self, doc: u64) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let asks = d.asks && !d.given_up;
		if d.told != Some(asks)
			&& d.resuming.is_none()
			&& let (Some(handle), Some(link)) = (d.handle, self.links.get(&d.host))
			&& link.up()
			&& link.answers_saves()
		{
			d.told = Some(asks);
			link.send(Request::Asks { handle, replica: d.replica, asks });
		}
	}

	/// Reads `doc` again from its hub once its replica is out of step with
	/// it (a change that does not fit the text here): the hub's text comes
	/// as after a lost buffer ([`FileEvent::Reopened`]), and the text here
	/// becomes the conflict's "mine". Applying the change anyway crashed.
	pub fn resync(&mut self, doc: u64) {
		tracing::warn!(id = doc, "file replica out of step with its host; reading it again");
		self.read_again(doc);
	}

	/// Opens `doc` again by its path, in place of the buffer it has.
	fn read_again(&mut self, doc: u64) {
		let old = self.part(doc);
		self.ask_open(doc);
		// After the open: closing the last replica first would drop the hub's
		// buffer, and with it unsaved changes of other windows.
		if let Some(d) = self.docs.get(&doc)
			&& let (Some(handle), Some(link)) = (old, self.links.get(&d.host))
		{
			link.send(Request::Close { handle });
		}
	}

	/// Takes `doc` off its hub's buffer, to be opened again under a ticket of
	/// its own; the handle it had.
	fn part(&mut self, doc: u64) -> Option<u64> {
		let ticket = self.ticket();
		let d = self.docs.get_mut(&doc)?;
		if let Some(before) = d.resuming.replace(ticket) {
			self.tickets.remove(&before);
		}
		self.tickets.insert(ticket, Ticket::Resume(doc));
		let (host, old) = (d.host, d.handle.take());
		if let Some(handle) = old {
			d.was = handle >> HUB_BITS << HUB_BITS;
			self.unname(host, handle, doc);
		}
		old
	}

	/// Asks for `doc`, which has no buffer, by its path: under the ticket it
	/// is read again with, else its own, and then not before the window let go
	/// of the copy it closed.
	fn ask_open(&mut self, doc: u64) {
		let waiting = self.letting_go(doc);
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		d.waiting = waiting && d.resuming.is_none();
		if d.waiting {
			return;
		}
		d.astray = false;
		let (host, id) = (d.host, d.resuming.unwrap_or(doc));
		let request = Request::Open { id, path: d.path.clone(), create: d.create };
		self.ask(host, id, request);
	}

	/// The app put `doc`'s text back after it was read again
	/// ([`FileEvent::Reopened`], once [`FileEvent::Loaded`]): what was asked
	/// meanwhile goes on. Unless `stands`, the file is not the one the text
	/// was changed from: saves asked before that was known are dropped, and
	/// which. Nothing yet while its hub decides about the text
	/// ([`FileEvent::Returned`]).
	pub fn settled(&mut self, doc: u64, stands: bool) -> Vec<u64> {
		let mut dropped = Vec::new();
		let Some(d) = self.docs.get_mut(&doc) else {
			return dropped;
		};
		if !d.is_note() && d.keeps() || !std::mem::take(&mut d.settling) {
			return dropped;
		}
		if !stands {
			d.held.retain(|held| {
				let Held::Save { save, to: None, .. } = held else {
					return true;
				};
				dropped.push(*save);
				false
			});
		}
		self.pump(doc);
		dropped
	}

	/// `from`, a file or a folder, was renamed or moved to `to` on its host:
	/// the host's buffers of the files there follow, in every window
	/// ([`FileEvent::Moved`]). Nothing for a hub too old to.
	pub fn moved(&mut self, from: &FileRef, to: &FileRef) {
		let id = self.ticket();
		let host = from.host;
		let (from, to) = (path_string(&from.path), path_string(&to.path));
		let link = self.links.get(&host).filter(|l| l.up());
		if link.is_some_and(|l| !l.follows()) {
			return;
		}
		let up = link.is_some();
		// What is asked by its path from now on is asked by the new one; an
		// open under way still names the old one.
		for (&doc, d) in &mut self.docs {
			if d.host == host
				&& d.handle.is_none()
				&& let Some(path) = renamed(&d.path, &from, &to)
			{
				let before = std::mem::replace(&mut d.path, path);
				if !up {
					self.before.entry(doc).or_insert(before);
				}
				d.astray = up;
			}
		}
		for (&id, ticket) in &mut self.tickets {
			if let Ticket::Watch(h, asked, _) = ticket
				&& *h == host
				&& let Some(path) = renamed(asked, &from, &to)
			{
				let before = std::mem::replace(asked, path);
				if !up {
					self.before.entry(id).or_insert(before);
				}
			}
		}
		// Moved on before a hub heard of it: one rename.
		if let Some(last) = self.renames.last_mut()
			&& last.host == host
			&& !last.sent
			&& last.to == from
		{
			last.to = to;
			if last.from == last.to {
				self.renames.pop();
			}
		} else {
			if self.renames.len() == MAX_RENAMES {
				self.renames.remove(0);
			}
			self
				.renames
				.push(Rename { id, host, from, to, sent: false });
		}
		if up {
			self.tell_renames(host, id);
		}
	}

	/// Tells `host`'s hub, linked now, the renames from request `since` on.
	/// One too old to follow them is told nothing, and asked by the paths from
	/// before them.
	fn tell_renames(&mut self, host: HostId, since: u64) {
		let Some(link) = self.links.get(&host).filter(|l| l.up()) else {
			return;
		};
		let follows = link.follows();
		self.before.retain(|id, before| {
			let path = match (self.docs.get_mut(id), self.tickets.get_mut(id)) {
				(Some(d), _) if d.host == host => &mut d.path,
				(None, Some(Ticket::Watch(h, path, _))) if *h == host => path,
				(None, None) => return false,
				_ => return true,
			};
			if !follows {
				*path = std::mem::take(before);
			}
			false
		});
		if follows {
			for r in &mut self.renames {
				if r.host == host && r.id >= since {
					link.send(Request::Moved {
						id:    r.id,
						key:   self.seed.wrapping_add(r.id),
						// Only one told as it is made is about what is there now.
						fresh: since == r.id,
						from:  r.from.clone(),
						to:    r.to.clone(),
					});
					r.sent = true;
				}
			}
		} else {
			self.renames.retain(|r| r.host != host);
		}
	}

	/// Keeps `text`, what `doc`'s replica held when its buffer was lost
	/// ([`FileEvent::Reopened`]), until a hub took it back; nothing when all
	/// of it was on disk.
	pub fn keep(&mut self, doc: u64, text: Rope) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let Some(at) = d.lost.iter().position(|l| l.text.is_none()) else {
			return;
		};
		if text.len() > MAX_RECOVER {
			// The app puts it back itself, or finds it there.
			if d.lost.remove(at).typed {
				d.own = Some(d.sync.version());
			}
			return;
		}
		d.lost[at].text = Some(text);
		if d.lost.len() > MAX_LOST {
			// What a hub had acknowledged is the likelier one to be on disk.
			let at = d.lost.iter().position(|l| !l.pending).unwrap_or(0);
			let lost = d.lost.remove(at);
			if let Some(text) = lost.text.filter(|_| !d.is_note()) {
				self.events.push(FileEvent::Draft { host: d.host, text });
			}
		}
		self.give_back(doc);
	}

	/// Whether `doc`'s unsaved text goes back through its hub
	/// ([`Self::keep`]), which decides what becomes of it.
	pub fn keeps(&self, doc: u64) -> bool {
		self.docs.get(&doc).is_some_and(Doc::keeps)
	}

	/// Whether the app may put `text`, unsaved text of `doc` its hub does not
	/// weigh, back over the fresh one ([`FileEvent::Loaded`]). Not where that
	/// has unsaved changes, which may be someone else's: `text` opens as a note
	/// then.
	pub fn puts_back(&mut self, doc: u64, text: &Rope) -> bool {
		let Some(d) = self.docs.get_mut(&doc) else {
			return false;
		};
		if d.is_note() || d.clean == Some(d.sync.version()) {
			return true;
		}
		d.own = None;
		self.set_aside(doc, text.snapshot());
		Wake::Later(self.wake.clone()).wake();
		false
	}

	/// The app put text back into `doc` that did not grow from its file as it
	/// is, `disk`: only a save told to writes over that.
	pub fn outgrown(&mut self, doc: u64, disk: Disk) {
		if let Some(d) = self.docs.get_mut(&doc) {
			d.behind = Some(disk);
		}
	}

	/// Has `text`, unsaved text of `doc` that does not go into its buffer, open
	/// as a note. A file's buffer holds what others typed: what was asked of
	/// the text is not asked of theirs.
	fn set_aside(&mut self, doc: u64, text: Rope) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let note = d.is_note();
		self.events.push(FileEvent::Draft { host: d.host, text });
		if note {
			return;
		}
		self.fail_saves(doc, true, unconfirmed());
		if let Some(d) = self.docs.get_mut(&doc) {
			d.held.retain(|h| matches!(h, Held::Close));
		}
		self.events.push(FileEvent::Returned { doc, held: false });
	}

	/// Has every text file `doc` holds from lost buffers open as a note: no
	/// hub will take them.
	fn draft_lost(&mut self, doc: u64) {
		if let Some(d) = self.docs.get_mut(&doc)
			&& !d.is_note()
			&& d.keeps()
		{
			let host = d.host;
			let texts = d.lost.drain(..).filter_map(|l| l.text);
			self
				.events
				.extend(texts.map(|text| FileEvent::Draft { host, text }));
			self.events.push(FileEvent::Returned { doc, held: false });
			Wake::Later(self.wake.clone()).wake();
		}
	}

	/// Sends the texts `doc` holds from lost buffers to its hub, once it
	/// loaded there; each stays until the hub answers.
	fn give_back(&mut self, doc: u64) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let (Some(handle), Some(link)) = (d.handle, self.links.get(&d.host)) else {
			return;
		};
		if !link.up() || !d.loaded || d.resuming.is_some() || d.refused {
			return;
		}
		if !link.recovers(d.is_note()) {
			// The hub that was to have them is gone, and this one is older.
			self.draft_lost(doc);
			return;
		}
		for lost in d.lost.iter_mut().filter(|l| !l.given) {
			let Some(text) = &lost.text else {
				continue;
			};
			lost.given = true;
			let id = self.next;
			self.next += 1;
			self
				.tickets
				.insert(id, Ticket::Recover(doc, lost.handle, lost.replica));
			link.send(Request::Recover {
				id,
				handle,
				base: lost.base,
				was: lost.handle,
				replica: lost.replica,
				version: lost.version,
				pending: lost.pending,
				text: text.snapshot(),
			});
		}
	}

	/// Saves `doc` (to `to` for Save As) once the window's changes are
	/// acknowledged; `over` is the disk content hash the user chose to
	/// overwrite after a [`SaveFailure::Changed`]. Returns the save's number,
	/// which a [`FileEvent::Saved`] or [`FileEvent::SaveFailed`] answers.
	pub fn save(&mut self, doc: u64, to: Option<PathBuf>, over: Option<u64>) -> u64 {
		self.hold_save(doc, to, over, false)
	}

	/// [`Files::save`] that also creates missing parent directories (after
	/// [`Error::MissingParent`], the user chose "Create folders").
	pub fn save_creating(&mut self, doc: u64, to: Option<PathBuf>, over: Option<u64>) -> u64 {
		self.hold_save(doc, to, over, true)
	}

	/// Queues a save of `doc` and returns its number.
	fn hold_save(
		&mut self,
		doc: u64,
		to: Option<PathBuf>,
		over: Option<u64>,
		create_dirs: bool,
	) -> u64 {
		let save = self.ticket();
		if self.docs.get(&doc).is_none_or(|d| d.refused) {
			// Its hub let go of it or refused its changes: nothing is sent.
			self.save_failed(doc, Error::Denied, vec![save]);
			Wake::Later(self.wake.clone()).wake();
			return save;
		}
		let behind = self.docs.get(&doc).and_then(|d| d.behind);
		if let Some(disk) = behind.filter(|disk| to.is_none() && over != Some(disk.hash)) {
			let failure = SaveFailure::Changed(disk);
			self
				.events
				.push(FileEvent::SaveFailed { doc, failure, saves: vec![save] });
			Wake::Later(self.wake.clone()).wake();
			return save;
		}
		let to = to.map(|p| path_string(&p));
		self.hold(doc, Held::Save { save, to, over, create_dirs, late: false });
		save
	}

	/// Whether `doc`'s hub answers each save. An older one may drop a save
	/// asked while another runs and never say so ([`Files::give_up`]).
	pub fn answers_saves(&self, doc: u64) -> bool {
		self
			.docs
			.get(&doc)
			.and_then(|d| self.links.get(&d.host))
			.is_some_and(Link::answers_saves)
	}

	/// Fails save `save` of `doc` if it was sent to an older hub and not
	/// answered; whether to check again as much later: it still waits to be
	/// sent, or did until now. A hub that answers each save is waited for.
	pub fn give_up(&mut self, doc: u64, save: u64) -> bool {
		let answers = self.answers_saves(doc);
		let Some(d) = self.docs.get_mut(&doc) else {
			return false;
		};
		if let Some(at) = d.saves.iter().position(|sent| sent.save == save) {
			if answers {
				return false;
			}
			if std::mem::take(&mut d.saves[at].late) {
				return true;
			}
			d.saves.remove(at);
			self
				.tickets
				.retain(|_, t| !matches!(t, Ticket::Confirm(_, s, ..) if *s == save));
			self.save_failed(doc, unconfirmed(), vec![save]);
			self.pump(doc);
			return false;
		}
		d.held.iter_mut().any(|held| match held {
			Held::Save { save: waiting, late, .. } if *waiting == save => {
				*late = true;
				true
			},
			_ => false,
		})
	}

	/// Drops `doc`'s unsaved changes: its text becomes the disk's (as an
	/// [`FileEvent::Edited`] from [`Origin::Disk`]).
	pub fn revert(&mut self, doc: u64) {
		self.forsake(doc);
		self.hold(doc, Held::Revert { leaving: false });
	}

	/// The window leaves `doc` without saving: its unsaved changes go, unless
	/// another window shows them and asks about them itself
	/// ([`Files::set_asks`]). What the hub does not have yet stays here, unless
	/// a save asked before needs it. An older hub cannot tell who shows the
	/// text: it drops it for every window, as for [`Files::revert`].
	pub fn discard(&mut self, doc: u64) {
		self.forsake(doc);
		if let Some(d) = self.docs.get_mut(&doc) {
			d.given_up = true;
		}
		self.hold(doc, Held::Revert { leaving: true });
	}

	/// Why `doc` takes no change from a view that asks nothing about unsaved
	/// text (a board): its hub has yet to hear that the text here was given up,
	/// and what goes in before that goes with it.
	pub fn leaving(&self, doc: u64) -> Option<String> {
		let d = self.docs.get(&doc)?;
		d.leaves().then(|| link_down().to_string())
	}

	/// The user drops file `doc`'s unsaved text: what waits to go back to its
	/// hub goes too, and what was sent there is reverted after it.
	fn forsake(&mut self, doc: u64) {
		if let Some(d) = self.docs.get_mut(&doc)
			&& !d.is_note()
			&& d.keeps()
		{
			d.lost.clear();
			self.events.push(FileEvent::Returned { doc, held: true });
			Wake::Later(self.wake.clone()).wake();
		}
	}

	/// Reads `doc`'s file again in `encoding` (an `encoding_rs` label),
	/// dropping unsaved changes.
	pub fn reopen(&mut self, doc: u64, encoding: &str) {
		self.forsake(doc);
		self.hold(doc, Held::Reopen(encoding.to_owned()));
	}

	/// The window no longer shows `doc`: the last window closing a file
	/// drops its buffer, saved or not (ask before closing a dirty one).
	pub fn close(&mut self, doc: u64) {
		if let Some(Ticket::Watch(host, ..)) = self.tickets.get(&doc) {
			if let Some(link) = self.links.get(host) {
				link.send(Request::Unwatch { id: doc });
			}
			self.tickets.remove(&doc);
			return;
		}
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		if std::mem::take(&mut d.settling) {
			// Asked of a text no block is left to put back.
			d.held.retain(|h| matches!(h, Held::Revert { .. }));
		}
		// Changes not acknowledged yet still go first (a note closed right
		// after typing keeps its last keystrokes), as do text a lost buffer had
		// not written and what waits for its turn; the hub lets go after.
		let gives = d.keeps()
			&& self
				.links
				.get(&d.host)
				.is_none_or(|l| l.recovers(d.is_note()));
		let waits = gives || !d.held.is_empty() || !d.sync.is_synced();
		if d.handle.is_some() && !d.refused && waits {
			self.hold(doc, Held::Close);
			return;
		}
		if let (Some(handle), Some(link)) = (d.handle, self.links.get(&d.host)) {
			link.send(Request::Close { handle });
		}
		self.let_go(doc);
	}

	/// Drops closed document `doc` and the requests it has in flight.
	fn let_go(&mut self, doc: u64) {
		self.tickets.retain(|&t, ticket| {
			t != doc
				&& !matches!(ticket,
				Ticket::Resume(d) | Ticket::Recover(d, ..) | Ticket::Confirm(d, ..) if *d == doc)
		});
		self.forget(doc);
	}

	/// Whether `doc`'s replica differs from the file on disk (never for a
	/// note: its hub saves it by itself).
	pub fn dirty(&self, doc: u64) -> bool {
		self.docs.get(&doc).is_some_and(Doc::dirty)
	}

	/// Whether `doc`'s unsaved text has changes made in this window, as far as
	/// it knows: not when all of those are on disk and only another window's
	/// are not.
	pub fn edits(&self, doc: u64) -> bool {
		self.docs.get(&doc).is_some_and(Doc::edits)
	}

	/// Stages `hunk` (a unified-diff hunk of `doc`'s text against its
	/// index) into its repository's index; the answer comes as a
	/// [`FileEvent::Git`] with `staged`.
	pub fn stage(&mut self, doc: u64, hunk: String) {
		let Some(d) = self.docs.get(&doc) else {
			return;
		};
		if let (Some(handle), Some(link)) = (d.handle, self.links.get(&d.host)) {
			link.send(Request::Stage { handle, hunk });
		}
	}

	/// Deletes note `file` (`note:<id>`) on its host for good: its text
	/// and its file. While the host's link is down the deletion waits and
	/// goes when it is back.
	pub fn delete_note(&mut self, file: &FileRef) {
		let path = path_string(&file.path);
		// Changes still on their way to it (a close waiting for them) go
		// with it.
		let gone: Vec<u64> = self
			.docs
			.iter()
			.filter(|(_, d)| d.host == file.host && d.path == path)
			.map(|(&id, _)| id)
			.collect();
		for doc in gone {
			self.let_go(doc);
		}
		match self.links.get(&file.host).filter(|l| l.up()) {
			Some(link) => link.send(Request::DeleteNote { path }),
			None => self.deletions.push((file.host, path)),
		}
	}

	/// Queues `held` for `doc` and sends it when nothing is unacknowledged.
	fn hold(&mut self, doc: u64, held: Held) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		d.held.push(held);
		self.pump(doc);
	}

	/// Sends `doc`'s next change, or its held requests once it is in sync.
	fn pump(&mut self, doc: u64) {
		let Some(d) = self.docs.get_mut(&doc) else {
			return;
		};
		let (Some(handle), Some(link)) = (d.handle, self.links.get(&d.host)) else {
			return;
		};
		if !link.up() || d.resuming.is_some() || d.refused || d.sync.inflight_seq().is_some() {
			return;
		}
		if link.answers_saves() && d.closing() && d.leaves() {
			d.sync = ot::Client::new(d.sync.version());
		}
		if let Some(out) = d.sync.send() {
			link.send(Request::Edit {
				handle,
				base: out.base,
				seq: out.seq,
				changes: out.changes.clone(),
			});
			return;
		}
		if !d.sync.is_synced() || d.keeps() && link.recovers(d.is_note()) || d.settling {
			return;
		}
		let mut closed = false;
		// An older hub keeps one save to run next and does not say which one it
		// answers: it is asked for the next once it answered.
		let one = !link.answers_saves();
		let due = d
			.held
			.iter()
			.scan(!d.saves.is_empty(), |busy, h| {
				let save = h.save().is_some();
				let goes = !(one && save && *busy);
				*busy |= save;
				goes.then_some(())
			})
			.count();
		for held in d.held.drain(..due) {
			closed |= matches!(held, Held::Close);
			if matches!(held, Held::Revert { leaving: true }) {
				d.told = Some(false);
			}
			link.send(match held {
				Held::Save { save, to, over, create_dirs, late } => {
					let version = d.sync.version();
					d.saves.push(Sent { save, version, to: to.clone(), late });
					Request::Save { handle, version, to, over, create_dirs, save }
				},
				Held::Revert { leaving } => Request::Revert { handle, leaving },
				Held::Reopen(encoding) => Request::Reopen { handle, encoding },
				Held::Close => Request::Close { handle },
			});
		}
		if closed {
			self.let_go(doc);
		}
	}

	/// Asks `host`'s hub to pick up every document the window has there
	/// (a link that came back, or a new one), re-sending opens not
	/// answered.
	fn resume(&mut self, host: HostId) {
		// First: watches and documents go on where the renames put them.
		self.tell_renames(host, 0);
		if let Some(link) = self.links.get(&host).filter(|l| l.up()) {
			if let Some(config) = &self.lsp_config {
				link.send(Request::LspConfig { config: config.clone() });
			}
			self.deletions.retain(|(h, path)| {
				let here = *h == host;
				if here {
					link.send(Request::DeleteNote { path: path.clone() });
				}
				!here
			});
			for (&id, ticket) in &self.tickets {
				if let Ticket::Watch(h, path, _) = ticket
					&& *h == host
				{
					link.send(Request::Watch { id, path: path.clone() });
				}
			}
		}
		// What the link before was given and did not answer goes again.
		let docs = &mut self.docs;
		self.tickets.retain(|_, ticket| {
			!matches!(ticket, Ticket::Recover(d, ..) if docs.get(d).is_none_or(|d| d.host == host))
		});
		for d in docs.values_mut().filter(|d| d.host == host) {
			for lost in &mut d.lost {
				lost.given = false;
			}
		}
		let docs: Vec<u64> = self
			.docs
			.iter()
			.filter(|(_, d)| d.host == host)
			.map(|(&id, _)| id)
			.collect();
		for doc in docs {
			let d = &self.docs[&doc];
			let Some(handle) = d.handle else {
				self.ask_open(doc);
				continue;
			};
			// Where this window's renames put it: a hub that never had its buffer
			// knows it by its path alone.
			let path = self
				.renames
				.iter()
				.filter(|r| r.host == host)
				.fold(d.asked.as_ref().unwrap_or(&d.path).clone(), |path, r| {
					renamed(&path, &r.from, &r.to).unwrap_or(path)
				});
			let ticket = self.ticket();
			let d = self.docs.get_mut(&doc).expect("listed above");
			d.resuming = Some(ticket);
			d.asked = (path != d.path).then(|| path.clone());
			// The rest of a text cut off as it loaded never comes: catching up
			// from its version would leave the replica a piece of it. A version
			// no buffer has reads it again whole.
			let request = if d.loaded || d.create {
				Request::Resume {
					id: ticket,
					path,
					handle,
					replica: d.replica,
					version: if d.loaded { d.sync.version() } else { u64::MAX },
				}
			} else {
				Request::Open { id: ticket, path, create: d.create }
			};
			self.tickets.insert(ticket, Ticket::Resume(doc));
			self.ask(host, ticket, request);
		}
	}

	/// What the hubs said since the last call: apply them in order.
	pub fn poll(&mut self) -> impl Iterator<Item = FileEvent> + '_ {
		let _span = tracing::trace_span!("file_client_poll").entered();
		let inbound: Vec<_> = self.inbox.try_iter().collect();
		for (host, link, inbound) in inbound {
			// A link since replaced or dropped: its news is stale (a lost
			// daemon connection's `Lost` would end the new link).
			if self.links.get(&host).is_none_or(|l| l.id() != link) {
				continue;
			}
			match inbound {
				Inbound::Reply(reply) => self.reply(host, reply),
				Inbound::Down => {
					if let Some(Link::Daemon { up, .. }) = self.links.get_mut(&host) {
						*up = false;
					}
					self.events.push(FileEvent::LspDisconnected { host });
					self.fail_reads(host, "the host's link is down");
					self.fail_sent(host);
				},
				Inbound::Up => {
					if let Some(Link::Daemon { up, .. }) = self.links.get_mut(&host) {
						*up = true;
					}
					self.resume(host);
				},
				Inbound::Lost => self.disconnect(host),
			}
		}
		self.events.drain(..)
	}

	/// The document `host`'s `handle` names.
	fn doc_of(&self, host: HostId, handle: u64) -> Option<u64> {
		self.by_handle.get(&(host, handle)).copied()
	}

	/// Applies one reply of `host`'s hub.
	#[expect(clippy::too_many_lines, reason = "one arm per reply, each short")]
	fn reply(&mut self, host: HostId, reply: Reply) {
		tracing::trace!(
			host,
			kind = match &reply {
				Reply::Meta { .. } => "meta",
				Reply::Chunk { .. } => "chunk",
				Reply::Bytes { .. } => "bytes",
				Reply::Stat { .. } => "stat",
				Reply::Edited { .. } => "edited",
				Reply::Saved { .. } => "saved",
				Reply::SaveFailed { .. } => "save_failed",
				Reply::Changed { .. } => "changed",
				Reply::Refused { .. } => "refused",
				Reply::Failed { .. } => "failed",
				Reply::Git { .. } => "git",
				Reply::Resumed { .. } => "resumed",
				Reply::Moved { .. } => "moved",
				Reply::Found { .. } => "found",
				Reply::LspResponse { .. } => "lsp_response",
				Reply::LspDiagnostics { .. } => "lsp_diagnostics",
				Reply::LspStatus { .. } => "lsp_status",
				Reply::Replaced { .. } => "replaced",
				Reply::Formatted { .. } => "formatted",
				Reply::WorkspaceSymbols { .. } => "workspace_symbols",
			},
			"file message received"
		);
		match reply {
			Reply::Meta { id: 0, handle, replica: _, meta, version, size } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let follows = self.links.get(&host).is_some_and(Link::follows);
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				if follows && d.path != meta.path && !d.is_note() {
					self
						.events
						.push(FileEvent::Moved { doc, to: meta.path.clone() });
				}
				d.path.clone_from(&meta.path);
				d.asked = None;
				if meta.clean {
					d.clean = Some(version);
					d.base = meta.disk;
					d.behind = None;
				} else if d.clean == Some(version) {
					// What was saved did not reach the file after all.
					d.clean = None;
				}
				if d.loaded {
					d.latest = Some((meta.clone(), version, size));
				}
				self
					.events
					.push(FileEvent::Meta { doc, meta, version, size, first: false });
			},
			Reply::Meta { id, handle, replica, meta, version, size } => {
				let resumed = match self.tickets.get(&id) {
					Some(Ticket::Open) => None,
					Some(Ticket::Resume(doc)) => Some(*doc),
					_ => {
						// Closed before the hub answered: let go of the replica.
						if let Some(link) = self.links.get(&host) {
							link.send(Request::Close { handle });
						}
						return;
					},
				};
				let doc = resumed.unwrap_or(id);
				if resumed.is_some() {
					self.tickets.remove(&id);
				}
				let link = self.links.get(&host);
				let follows = link.is_some_and(Link::follows);
				let Some(d) = self.docs.get_mut(&doc) else {
					return;
				};
				// Asked by a name the file no longer had: its hub brings the
				// buffer after it, unless nothing was there.
				let wanted = (std::mem::take(&mut d.astray) && meta.disk.is_none())
					.then(|| d.path.clone())
					.filter(|path| !same_path(path, &meta.path));
				// A restarted hub numbers anew: another document may hold the
				// old number already.
				let old = d.handle.replace(handle);
				if let Some(old) = old
					&& self.by_handle.get(&(host, old)) == Some(&doc)
				{
					self.by_handle.remove(&(host, old));
				}
				// A note's text from a copy out of step is of no known hub.
				let was = old.unwrap_or_else(|| if d.is_note() { 0 } else { d.was });
				let recovers = link.is_some_and(|l| l.recovers(d.is_note()));
				// The buffer whose text the user dropped is gone: this one has only
				// what others typed, unless it is as its journal left it. So may
				// the very one, changed since this window's copy of it went.
				let other = d.forsaken()
					&& old.is_some_and(|old| {
						if old == handle {
							d.closing() && version != d.sync.version()
						} else {
							!(meta.restored && version == 0)
						}
					});
				let dirty = d.restart(was, &meta, version, recovers);
				d.replica = replica;
				if follows && resumed.is_some() && d.path != meta.path && !d.is_note() {
					self
						.events
						.push(FileEvent::Moved { doc, to: meta.path.clone() });
				}
				d.path.clone_from(&meta.path);
				d.asked = None;
				d.total = size;
				d.resuming = None;
				d.refused = false;
				d.told = Some(true);
				self.by_handle.insert((host, handle), doc);
				self.tell_asks(doc);
				let d = self.docs.get_mut(&doc).expect("looked up above");
				if resumed.is_none() {
					self
						.events
						.push(FileEvent::Meta { doc, meta, version, size, first: true });
				} else {
					let mut dropped = d.hold_back();
					if other {
						dropped.extend(d.spare(meta.clean));
						self.events.push(FileEvent::Returned { doc, held: false });
					}
					// The saves sent were for the lost buffer; the others wait.
					self.fail_saves(doc, false, link_down());
					if !dropped.is_empty() {
						self.save_failed(doc, link_down(), dropped);
					}
					self
						.events
						.push(FileEvent::Reopened { doc, meta, version, size, dirty });
				}
				if let Some(path) = wanted {
					let d = self.docs.get_mut(&doc).expect("looked up above");
					d.path = path;
					self.read_again(doc);
				}
			},
			Reply::Chunk { handle, offset, text, done, last } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let link = self.links.get(&host);
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				let recovers = link.is_some_and(|l| l.recovers(d.is_note()));
				if offset == 0
					&& d.loaded
					&& let Some((meta, version, size)) = d.latest.take()
				{
					// Too much changed while the text came: the hub sends a newer
					// one whole, which has more of a file than the text here.
					d.restart(handle, &meta, version, recovers);
					d.total = size;
					let dropped = d.hold_back();
					if !dropped.is_empty() {
						self.save_failed(doc, link_down(), dropped);
					}
					self
						.events
						.push(FileEvent::Reopened { doc, meta, version, size, dirty: false });
				}
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				let total = d.total;
				d.loaded = last;
				let offset = usize::try_from(offset).unwrap_or(usize::MAX);
				self
					.events
					.push(FileEvent::Chunk { doc, offset, text, done, total });
				if last {
					self.tickets.remove(&doc);
					self.events.push(FileEvent::Loaded { doc });
					self.give_back(doc);
					self.pump(doc);
				}
			},
			Reply::Bytes { id, offset, bytes, size, last } => {
				match self.tickets.get_mut(&id) {
					Some(Ticket::Thumbnail(owner, received)) if *owner == host => {
						let end = *received + bytes.len() as u64;
						if offset != *received
							|| size > super::wire::MAX_THUMBNAIL_BYTES
							|| bytes.is_empty()
							|| end > size
							|| last != (end == size)
						{
							self.fail(id, Error::Io(String::from("invalid thumbnail response")));
							return;
						}
						*received = end;
					},
					Some(Ticket::Bytes(reading)) if reading.host == host => {
						// A window's last piece: the read goes on with the next,
						// unless it reached the end asked for or the file's.
						if last {
							reading.asking = false;
							let at = offset.saturating_add(bytes.len() as u64);
							let more = at < size.min(reading.end);
							let ended = !more;
							if more {
								reading.next = at;
							}
							if ended {
								self.tickets.remove(&id);
							}
							self.events.push(FileEvent::Bytes {
								ticket: id,
								offset,
								bytes,
								size,
								last: ended,
							});
							self.ask_reads(host);
							return;
						}
					},
					_ => return,
				}
				if last {
					self.tickets.remove(&id);
				}
				self
					.events
					.push(FileEvent::Bytes { ticket: id, offset, bytes, size, last });
			},
			Reply::Stat { id, path, stat } => match self.tickets.get(&id) {
				Some(Ticket::Confirm(..)) => {
					let Some(Ticket::Confirm(doc, save, at, disk)) = self.tickets.remove(&id) else {
						return;
					};
					// Another window's save, or a file changed since: the answer
					// to this one may still come ([`Self::give_up`]).
					let wrote = same_path(&at, &path)
						&& stat.is_ok_and(|s| (s.size, s.mtime) == (disk.size, disk.mtime));
					let Some(d) = self.docs.get_mut(&doc).filter(|_| wrote) else {
						return;
					};
					let Some(sent) = d.saves.iter().position(|sent| sent.save == save) else {
						return;
					};
					d.saves.remove(sent);
					let clean = !d.dirty();
					self
						.events
						.push(FileEvent::Saved { doc, disk, clean, saves: vec![save] });
					self.pump(doc);
				},
				Some(Ticket::Stat(_)) => {
					self.tickets.remove(&id);
					self.events.push(FileEvent::Stat { ticket: id, path, stat });
				},
				Some(Ticket::Watch(..)) => {
					if stat.is_ok()
						&& let Some(Ticket::Watch(_, asked, named)) = self.tickets.get_mut(&id)
						&& let Some(before) = named.replace(path.clone())
						&& before != path
					{
						asked.clone_from(&path);
						self.events.push(FileEvent::Moved { doc: id, to: path });
					}
					self.events.push(FileEvent::Watched { doc: id, stat });
				},
				_ => {},
			},
			Reply::Edited { handle, version, origin, seq, changes } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				if origin == d.replica && origin != DISK && origin != REPLACE {
					if d.sync.inflight_seq() == Some(seq) {
						d.sync.ack(version);
						d.own = Some(version);
						self.events.push(FileEvent::Edited {
							doc,
							changes: ChangeSet::default(),
							origin: Origin::Local,
							ack: true,
						});
						self.pump(doc);
					}
					return;
				}
				let Some(changes) = d.sync.remote(version, &changes) else {
					self.resync(doc);
					return;
				};
				let origin = if origin == DISK {
					Origin::Disk
				} else if origin == REPLACE {
					Origin::Replace
				} else {
					Origin::Remote
				};
				self
					.events
					.push(FileEvent::Edited { doc, changes, origin, ack: false });
				self.changed(doc);
			},
			Reply::Saved { handle, version, disk, save } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let answers = self.links.get(&host).is_some_and(Link::answers_saves);
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				d.clean = Some(version);
				d.base = Some(disk);
				d.behind = None;
				let clean = !d.dirty();
				let mut asked = None;
				let saves = d
					.saves
					.extract_if(.., |sent| {
						if answers {
							return sent.save == save;
						}
						// An older hub tells of any window's save: this one is
						// written with it, but for a Save As, of which the file
						// there tells.
						if sent.version > version {
							return false;
						}
						if let Some(to) = &sent.to {
							asked = Some((sent.save, to.clone()));
						}
						sent.to.is_none()
					})
					.map(|sent| sent.save)
					.collect();
				let at = d.path.clone();
				self
					.events
					.push(FileEvent::Saved { doc, disk, clean, saves });
				if let Some((save, to)) = asked {
					let id = self.ticket();
					self
						.tickets
						.insert(id, Ticket::Confirm(doc, save, at, disk));
					self.ask(host, id, Request::Stat { id, path: to });
				}
				self.pump(doc);
			},
			Reply::SaveFailed { handle, failure, save } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let answers = self.links.get(&host).is_some_and(Link::answers_saves);
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				// An older hub has one save at a time, which this may be of.
				let saves: Vec<u64> = d
					.saves
					.extract_if(.., |sent| !answers || sent.save == save)
					.map(|sent| sent.save)
					.collect();
				self
					.tickets
					.retain(|_, t| !matches!(t, Ticket::Confirm(_, s, ..) if saves.contains(s)));
				self
					.events
					.push(FileEvent::SaveFailed { doc, failure, saves });
				self.pump(doc);
			},
			Reply::Changed { handle, version, disk, kind } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				// Its hub knows from here on.
				d.behind = None;
				match kind {
					DiskChange::Reloaded => {
						d.clean = Some(version);
						d.base = disk;
					},
					DiskChange::Modified => d.base = None,
					DiskChange::Deleted | DiskChange::Binary => {},
				}
				let clean = match kind {
					// Text on its way back to the hub is not in the replica.
					DiskChange::Binary => d.is_note() || !d.differs(),
					// A note is never dirty, yet its text can be in conflict with
					// its file.
					DiskChange::Modified => !(d.dirty() || d.differs()),
					DiskChange::Deleted | DiskChange::Reloaded => !d.dirty(),
				};
				if kind == DiskChange::Binary {
					// The hub let go of the buffer.
					self.fail_saves(doc, true, Error::Binary(disk.map_or(0, |d| d.size)));
					self.draft_lost(doc);
					self.let_go(doc);
				}
				self
					.events
					.push(FileEvent::Changed { doc, disk, kind, clean });
			},
			Reply::Refused { handle, reason } => {
				let Some(doc) = self.doc_of(host, handle) else {
					return;
				};
				let d = self.docs.get_mut(&doc).expect("handles name documents");
				d.refused = true;
				self.fail_saves(doc, true, Error::Io(reason.clone()));
				let mut closed = false;
				if let Some(d) = self.docs.get_mut(&doc) {
					closed = d.closing();
					d.held.clear();
				}
				self.draft_lost(doc);
				self.events.push(FileEvent::Refused { doc, reason });
				if closed {
					self.close(doc);
				}
			},
			Reply::Failed { id, error } => {
				if let Some(at) = self.renames.iter().position(|r| r.id == id) {
					self.renames.remove(at);
					self.events.push(FileEvent::Uncarried { error });
					return;
				}
				if let Some(&Ticket::Recover(doc, was, replica)) = self.tickets.get(&id) {
					self.tickets.remove(&id);
					if let Some(d) = self.docs.get_mut(&doc)
						&& let Some(at) = d
							.lost
							.iter()
							.position(|l| (l.handle, l.replica) == (was, replica))
						&& let Some(text) = d.lost.remove(at).text
					{
						self.set_aside(doc, text);
						self.pump(doc);
					}
					return;
				}
				// Asked by the name the file had: once more by the new one.
				let astray = match self.tickets.get(&id) {
					Some(Ticket::Open) => Some(id),
					Some(Ticket::Resume(doc)) => Some(*doc),
					_ => None,
				};
				if let Some(doc) = astray.filter(|doc| self.docs.get(doc).is_some_and(|d| d.astray)) {
					self.ask_open(doc);
					return;
				}
				let doc = match self.tickets.get(&id) {
					Some(Ticket::Resume(doc)) => Some(*doc),
					Some(_) => None,
					None => return,
				};
				match doc {
					// The file cannot be opened afresh: the document fails.
					Some(doc) => {
						self.tickets.remove(&id);
						self.fail_saves(doc, true, error.clone());
						self.draft_lost(doc);
						self.forget(doc);
						self.events.push(FileEvent::Failed { ticket: doc, error });
					},
					None => {
						self.fail(id, error);
						// A failed read leaves room for another of the host's.
						self.ask_reads(host);
					},
				}
			},
			Reply::Git { handle, bases, staged } => {
				if let Some(doc) = self.doc_of(host, handle) {
					self.events.push(FileEvent::Git { doc, bases, staged });
				}
			},
			Reply::Found { id, root, files, done, capped } => {
				if !matches!(self.tickets.get(&id), Some(Ticket::Search(_))) {
					return;
				}
				if done {
					self.tickets.remove(&id);
				}
				self
					.events
					.push(FileEvent::Found { ticket: id, root, files, done, capped });
			},
			Reply::Replaced { id, files_changed, replacements, open_buffers_updated, errors } => {
				if !matches!(self.tickets.get(&id), Some(Ticket::Replace(_))) {
					return;
				}
				self.tickets.remove(&id);
				self.events.push(FileEvent::Replaced {
					ticket: id,
					files_changed,
					replacements,
					open_buffers_updated,
					errors,
				});
			},
			Reply::Formatted { id, text, formatter, error } => {
				if !matches!(self.tickets.get(&id), Some(Ticket::Format(_))) {
					return;
				}
				self.tickets.remove(&id);
				self
					.events
					.push(FileEvent::Formatted { ticket: id, text, formatter, error });
			},
			Reply::WorkspaceSymbols { id, root, symbols, done } => {
				if !matches!(self.tickets.get(&id), Some(Ticket::WorkspaceSymbols(_))) {
					return;
				}
				if done {
					self.tickets.remove(&id);
				}
				self
					.events
					.push(FileEvent::WorkspaceSymbols { ticket: id, root, symbols, done });
			},
			Reply::Moved { id } => {
				let Some(at) = self.renames.iter().position(|r| r.id == id) else {
					return;
				};
				let r = self.renames.remove(at);
				// A buffer that stayed is still of the old path, whatever its
				// blocks were made to say when the file was renamed.
				for (&doc, d) in &self.docs {
					if d.host == host && d.handle.is_some() && renamed(&d.path, &r.from, &r.to).is_some()
					{
						self
							.events
							.push(FileEvent::Moved { doc, to: d.path.clone() });
					}
				}
			},
			Reply::Resumed { id, handle, version, saved } => {
				let doc = match self.tickets.remove(&id) {
					Some(Ticket::Resume(doc)) => doc,
					Some(Ticket::Recover(doc, was, replica)) => {
						if let Some(d) = self.docs.get_mut(&doc) {
							let taken = d
								.lost
								.iter()
								.position(|l| (l.handle, l.replica) == (was, replica))
								.map(|at| d.lost.remove(at));
							// Another hub does not know what of it was saved: the file
							// tells, being still the one the text grew from, or in
							// conflict with it.
							let hash = |disk: Option<Disk>| disk.map(|disk| disk.hash);
							let unsaved = |lost: &Lost| {
								was >> HUB_BITS == handle >> HUB_BITS
									|| d.base.is_none()
									|| hash(lost.base) == hash(d.base)
							};
							if taken.is_some_and(|lost| lost.typed && unsaved(&lost)) {
								d.own = d.own.max(Some(version));
							}
							if let Some((saved, _)) = saved {
								d.clean = Some(saved);
							}
							if !d.is_note() {
								self.events.push(FileEvent::Returned { doc, held: true });
							}
							self.pump(doc);
						}
						return;
					},
					_ => return,
				};
				let Some(d) = self.docs.get_mut(&doc) else {
					return;
				};
				d.resuming = None;
				d.told = None;
				if let Some(to) = d.asked.take()
					&& !d.is_note()
				{
					d.path.clone_from(&to);
					self.events.push(FileEvent::Moved { doc, to });
				}
				// Saved, by anyone, while the link was down.
				if let Some((saved, disk)) = saved
					&& d.clean != Some(saved)
				{
					d.clean = Some(saved);
					d.base = Some(disk);
					let clean = !d.dirty();
					self
						.events
						.push(FileEvent::Saved { doc, disk, clean, saves: Vec::new() });
				}
				// The catch-up acknowledged what the hub had. Of text given up, the
				// rest stays here.
				let known = self.links.get(&host).is_some_and(Link::answers_saves);
				if known && !d.sync.is_synced() && d.leaves() {
					d.sync = ot::Client::new(d.sync.version());
					if !d.closing() {
						// A board still shows it.
						return self.read_again(doc);
					}
				}
				self.tell_asks(doc);
				let (Some(d), Some(link)) = (self.docs.get(&doc), self.links.get(&host)) else {
					return;
				};
				// The rest goes again, under the same sequence numbers.
				if let Some(out) = d.sync.resend_from_acked() {
					link.send(Request::Edit {
						handle,
						base: out.base,
						seq: out.seq,
						changes: out.changes.clone(),
					});
				} else {
					self.pump(doc);
				}
				// What the link dropped of these went unanswered.
				self.give_back(doc);
			},
			Reply::LspResponse { id, ok, payload_json } => match self.tickets.remove(&id) {
				Some(Ticket::LspQuery(_)) => {
					self
						.events
						.push(FileEvent::LspQueryResponse { ticket: id, ok, payload_json });
				},
				Some(Ticket::Lsp(_)) => {
					self
						.events
						.push(FileEvent::LspResponse { ticket: id, ok, payload_json });
				},
				_ => {},
			},
			Reply::LspDiagnostics { handle, diagnostics } => {
				if let Some(doc) = self.doc_of(host, handle) {
					self
						.events
						.push(FileEvent::LspDiagnostics { doc, diagnostics });
				}
			},
			Reply::LspStatus { handle, server, language, workspace, status, capabilities } => {
				if let Some(doc) = self.doc_of(host, handle) {
					self.events.push(FileEvent::LspStatus {
						doc,
						server,
						language,
						workspace,
						status,
						capabilities,
					});
				}
			},
		}
	}
}

impl Doc {
	/// Whether it is a note.
	fn is_note(&self) -> bool {
		self.path.starts_with(NOTE_PREFIX)
	}

	/// Whether the replica differs from the disk.
	fn differs(&self) -> bool {
		self.clean != Some(self.sync.version()) || !self.sync.is_synced()
	}

	/// Whether the unsaved text has changes of this window's. Text still to be
	/// put back may be; which of a buffer's it opened on are is not known.
	fn edits(&self) -> bool {
		self.settling || self.typed()
	}

	/// Whether the hub's text has, or is to get, changes of this window's that
	/// are not on disk.
	fn typed(&self) -> bool {
		!self.sync.is_synced() || self.own.is_some_and(|own| self.clean < Some(own))
	}

	/// Whether it has text to give back to its hub.
	fn keeps(&self) -> bool {
		self.lost.iter().any(|l| l.text.is_some())
	}

	/// Starts over from the hub's text at `version`, which is still to come,
	/// after the buffer `was`. Whether the replica held text of its own the
	/// app puts back, unless it goes through its hub ([`Files::keep`]), as it
	/// does when that `recovers` it. Of a note's, whose hub saves it, only
	/// what the hub never had counts.
	fn restart(&mut self, was: u64, meta: &Meta, version: u64, recovers: bool) -> bool {
		// A piece of a text is nothing this window wrote, and what the user
		// dropped goes nowhere.
		let unsaved = self.loaded && self.differs() && !self.forsaken();
		let pending = !self.sync.is_synced();
		let own = self.typed() && !self.forsaken();
		if unsaved && recovers {
			self.lost.push(Lost {
				text: None,
				base: self.base,
				handle: was,
				replica: self.replica,
				version: self.sync.version(),
				pending,
				typed: own,
				given: false,
			});
		}
		self.sync = ot::Client::new(version);
		// Put back over the hub's text, or that has it already from a journal.
		// One a hub `recovers` is known once it is taken.
		self.own = (own && !recovers).then_some(version);
		self.clean = meta.clean.then_some(version);
		self.base = meta.disk;
		self.behind = None;
		self.loaded = false;
		self.latest = None;
		unsaved && (pending || !self.is_note())
	}

	/// Whether the user dropped this file's unsaved text, which its hub has not
	/// heard yet. Not when a save asked before that still waits for the text.
	fn forsaken(&self) -> bool {
		let first = self.held.iter().find(|h| !matches!(h, Held::Close));
		!self.is_note() && matches!(first, Some(Held::Revert { .. } | Held::Reopen(_)))
	}

	/// Whether that is because the window leaves the file ([`Files::discard`]).
	fn leaves(&self) -> bool {
		self.forsaken() && matches!(self.held.first(), Some(Held::Revert { leaving: true }))
	}

	/// Whether the window closed it, which its hub has not heard yet.
	fn closing(&self) -> bool {
		self.held.iter().any(|h| matches!(h, Held::Close))
	}

	/// Leaves the text of others in a buffer this window never saw alone, after
	/// [`Self::forsaken`]: what was asked of the one before is not asked of it.
	/// A `clean` one may still be read again or saved. The saves dropped.
	fn spare(&mut self, clean: bool) -> Vec<u64> {
		if clean {
			self.held.retain(|h| !matches!(h, Held::Revert { .. }));
			return Vec::new();
		}
		let dropped = self.held.iter().filter_map(Held::save).collect();
		self.held.retain(|h| matches!(h, Held::Close));
		dropped
	}

	/// Has what is held wait for the app to put its text back; the saves
	/// dropped instead.
	fn hold_back(&mut self) -> Vec<u64> {
		let close = self.closing();
		if !close && !self.is_note() {
			self.settling = true;
			return Vec::new();
		}
		// Closed: no block shows it any more, and only that is left to do, and
		// to give up its text. A note saves itself, and the rest was asked of the
		// text before.
		let leaves = self.leaves();
		let dropped = self.held.iter().filter_map(Held::save).collect();
		self.held.retain(|h| {
			close
				&& match h {
					Held::Close => true,
					Held::Revert { leaving } => leaves && *leaving,
					_ => false,
				}
		});
		dropped
	}

	/// Whether the user has text to save: never in a note. Text on its way
	/// back to the hub is some.
	fn dirty(&self) -> bool {
		!self.is_note() && (self.differs() || !self.lost.is_empty())
	}
}

#[cfg(all(test, native))]
mod tests {
	use std::time::{Duration, Instant};

	use super::*;
	use crate::{files::diff, session::hosts::LOCAL};

	#[test]
	fn a_rename_reaches_the_paths_below_it_by_the_hosts_rules() {
		let moved = |path, from, to| renamed(path, from, to);
		assert_eq!(moved("/a/b.txt", "/a", "/c").as_deref(), Some("/c/b.txt"));
		assert_eq!(moved("/ab.txt", "/a", "/c"), None);
		assert_eq!(moved(r"/a\b", "/a", "/c"), None, "a name, not a folder");
		assert_eq!(moved(r"C:\Dir\a.txt", "c:/dir", "C:/Dir2").as_deref(), Some(r"C:/Dir2\a.txt"));
		assert_eq!(moved(r"C:\a.txt", r"C:\a.txt", r"C:\A.txt").as_deref(), Some(r"C:\A.txt"));
	}

	/// The hub sends a loaded text whole once more (too much changed as it
	/// went out): cut off then, the piece is not the window's text.
	#[test]
	fn a_second_snapshot_cut_off_is_no_whole_text() {
		let dir = tempfile::tempdir().expect("temp dir");
		let hub = Arc::new(Hub::start(Some(dir.path().join("buffers"))).expect("hub"));
		let mut files = Files::new();
		files.in_process(LOCAL, &hub);
		let doc = files.open(&FileRef::local("note:0a1b2c"), true);
		let meta = Meta {
			path:      String::from("note:0a1b2c"),
			text:      stencil_textbuf::encoding::Meta::default(),
			lossy:     false,
			read_only: false,
			clean:     false,
			restored:  false,
			disk:      None,
		};
		let chunk = |text: &str, last| Reply::Chunk {
			handle: 7,
			offset: 0,
			text: Rope::from(text),
			done: 0,
			last,
		};
		for (id, version) in [(doc, 1), (0, 9)] {
			let meta = meta.clone();
			files.reply(LOCAL, Reply::Meta { id, handle: 7, replica: 9, meta, version, size: 5 });
			files.reply(LOCAL, chunk("whole", id == doc));
		}
		let d = &files.docs[&doc];
		assert!(!d.loaded);
		assert_eq!(d.sync.version(), 9, "edits start from the text shown");
		assert_eq!(d.lost.len(), 1, "the whole text before it is kept");
	}

	/// A hub too old to follow a rename (level 101) hears nothing of it, told
	/// as it is made or with the link down: no document lets go of its buffer
	/// or is asked for by the new path, where another window's may be.
	#[test]
	fn a_hub_too_old_to_follow_a_rename_is_asked_nothing_anew() {
		let old_hub = Client::replaying(MOVED_LEVEL - 1);
		let (from, to) = (FileRef::local("/d/old.txt"), FileRef::local("/d/new.txt"));
		let meta = Meta {
			path:      String::from("/d/old.txt"),
			text:      stencil_textbuf::encoding::Meta::default(),
			lossy:     false,
			read_only: false,
			clean:     true,
			restored:  false,
			disk:      None,
		};
		let mut files = Files::new();
		files.connect(LOCAL, &old_hub);
		let doc = files.open(&from, true);
		let opening = files.open(&from, true);
		let watch = files.ticket();
		files.watch(watch, &from);
		let open = Reply::Meta {
			id:      doc,
			handle:  7,
			replica: 9,
			meta:    meta.clone(),
			version: 0,
			size:    0,
		};
		files.reply(LOCAL, open);
		files.reply(LOCAL, Reply::Chunk {
			handle: 7,
			offset: 0,
			text:   Rope::new(),
			done:   0,
			last:   true,
		});
		let asked = |files: &Files| {
			let Some(Ticket::Watch(_, watched, _)) = files.tickets.get(&watch) else {
				panic!("still watched");
			};
			assert!(files.renames.is_empty() && files.before.is_empty());
			[&files.docs[&doc].path, &files.docs[&opening].path, watched].map(Clone::clone)
		};
		files.moved(&from, &to);
		assert_eq!(asked(&files), ["/d/old.txt"; 3]);
		let d = &files.docs[&doc];
		assert_eq!((d.handle, d.resuming), (Some(7), None), "kept its buffer");
		// Its save goes out at once.
		files.save(doc, None, None);
		assert!(files.docs[&doc].held.is_empty());

		files.disconnect(LOCAL);
		files.moved(&from, &to);
		files.connect(LOCAL, &old_hub);
		assert_eq!(asked(&files), ["/d/old.txt"; 3]);
		let d = &files.docs[&doc];
		assert_eq!(d.handle, Some(7), "resumes its buffer");
		let id = d.resuming.expect("resuming");
		files.reply(LOCAL, Reply::Meta { id, handle: 8, replica: 9, meta, version: 0, size: 0 });
		assert!(!files.poll().any(|e| matches!(e, FileEvent::Moved { .. })));
	}

	/// The link dropping as a file is read again, and a save asked before the
	/// text is back, lose neither.
	#[test]
	fn a_file_read_again_keeps_its_text_and_saves() {
		let dir = tempfile::tempdir().expect("temp dir");
		let dir = dir.path().canonicalize().expect("canonical");
		let old = dir.join("old.txt");
		std::fs::write(&old, "text\n").expect("write fixture");
		let hub = Arc::new(Hub::start(None).expect("hub"));
		let mut files = Files::new();
		files.in_process(LOCAL, &hub);
		let doc = files.open(&FileRef::local(&old), true);
		let mut rope = Rope::new();
		let mut mine = None;
		let mut again = false;
		let start = Instant::now();
		loop {
			let mut saved = false;
			let events: Vec<FileEvent> = files.poll().collect();
			for event in events {
				match event {
					FileEvent::Reopened { dirty, .. } => mine = dirty.then(|| rope.snapshot()),
					FileEvent::Chunk { offset, text, .. } => {
						let _ = rope.split_off(offset);
						rope.append(text);
					},
					FileEvent::Loaded { .. } if again => {
						let mine = mine.take().expect("the text was unsaved");
						let changes = diff::line_changes(&rope, &mine);
						changes.apply(&mut rope);
						files.edit(doc, &changes);
						files.settled(doc, true);
					},
					FileEvent::Loaded { .. } => {
						let changes = ChangeSet::insert(rope.len(), 0, "unsaved ");
						changes.apply(&mut rope);
						files.edit(doc, &changes);
						files.resync(doc);
						files.save(doc, None, None);
						files.in_process(LOCAL, &hub);
						again = true;
					},
					FileEvent::Saved { .. } => saved = true,
					_ => {},
				}
			}
			if saved {
				break;
			}
			assert!(start.elapsed() < Duration::from_secs(10), "never saved");
			std::thread::sleep(Duration::from_millis(2));
		}
		assert_eq!(std::fs::read_to_string(&old).expect("the file"), "unsaved text\n");
	}

	/// The link drops while an unsaved text still streams to a window that
	/// only opened it: the piece it has is no text of the window's to put
	/// back, and the rest is read again.
	#[test]
	fn a_text_cut_off_as_it_loaded_is_read_again_whole() {
		let dir = tempfile::tempdir().expect("temp dir");
		let file = dir.path().join("a.txt");
		std::fs::write(&file, "whole\ntext\n").expect("write fixture");
		let file = file.canonicalize().expect("canonical");
		let hub = Arc::new(Hub::start(Some(dir.path().join("buffers"))).expect("hub"));
		for path in [path_string(&file), String::from("note:0a1b2c")] {
			let mut files = Files::new();
			files.in_process(LOCAL, &hub);
			let doc = files.open(&FileRef::local(&path), true);
			let meta = Meta {
				path:      path.clone(),
				text:      stencil_textbuf::encoding::Meta::default(),
				lossy:     false,
				read_only: false,
				clean:     false,
				restored:  false,
				disk:      None,
			};
			files.reply(LOCAL, Reply::Meta {
				id: doc,
				handle: 7,
				replica: 9,
				meta,
				version: 3,
				size: 11,
			});
			files.reply(LOCAL, Reply::Chunk {
				handle: 7,
				offset: 0,
				text:   Rope::from("who"),
				done:   3,
				last:   false,
			});
			// What the first link answers itself is not heard any more.
			files.in_process(LOCAL, &hub);
			let start = Instant::now();
			let mut unsaved = None;
			loop {
				let events: Vec<FileEvent> = files.poll().collect();
				for event in &events {
					if let FileEvent::Reopened { dirty, .. } = event {
						unsaved = Some(*dirty);
					}
				}
				if events.contains(&FileEvent::Loaded { doc }) {
					break;
				}
				assert!(start.elapsed() < Duration::from_secs(10), "{path} never loaded");
				std::thread::sleep(Duration::from_millis(2));
			}
			assert_eq!(unsaved, Some(false), "{path}");
			assert!(files.docs[&doc].lost.is_empty(), "{path}");
		}
	}
}

#[cfg(all(test, desktop))]
mod save_tests {
	use super::{
		super::tests::{Window, fixture, hub},
		*,
	};
	use crate::{
		daemon::{client::recording, wire::VERSION},
		session::hosts::LOCAL,
	};

	/// Tern's older hubs keep one save to run next, answer with no number and
	/// compare on their own: this is what such a hub says, and hears.
	struct OldHub {
		files:  Files,
		client: Client,
		sent:   Arc<parking_lot::Mutex<Vec<crate::daemon::wire::Request>>>,
		doc:    u64,
	}

	impl OldHub {
		const DISK: Disk = Disk { mtime: 1, size: 0, inode: 0, hash: 1 };
		const HANDLE: u64 = 7;

		/// A window of a daemon at `level` with a clean file open.
		fn at(level: u32) -> Self {
			let (client, sent) = recording(level, None);
			let mut files = Files::new();
			files.connect(LOCAL, &client);
			let doc = files.open(&FileRef::local(Path::new("/w/a.txt")), true);
			let mut hub = Self { files, client, sent, doc };
			let meta = Meta {
				path:      String::from("/w/a.txt"),
				text:      stencil_textbuf::encoding::Meta::default(),
				lossy:     false,
				read_only: false,
				clean:     true,
				restored:  false,
				disk:      Some(Self::DISK),
			};
			hub.say(Reply::Meta {
				id: doc,
				handle: Self::HANDLE,
				replica: 1,
				meta,
				version: 0,
				size: 0,
			});
			hub
		}

		/// What the window makes of `reply`.
		fn say(&mut self, reply: Reply) -> Vec<FileEvent> {
			self.client.hear(crate::daemon::wire::Reply::File(reply));
			self.files.poll().collect()
		}

		fn saved(&mut self, save: u64) -> Vec<FileEvent> {
			let (handle, disk) = (Self::HANDLE, Self::DISK);
			self.say(Reply::Saved { handle, version: 0, disk, save })
		}

		fn failed(&mut self, save: u64) -> Vec<FileEvent> {
			let failure = SaveFailure::Error(Error::Io(String::from("disk full")));
			self.say(Reply::SaveFailed { handle: Self::HANDLE, failure, save })
		}
	}

	/// The saves `events` answered, and whether as written.
	fn answers(events: &[FileEvent]) -> Vec<(bool, Vec<u64>)> {
		events
			.iter()
			.filter_map(|e| match e {
				FileEvent::Saved { saves, .. } => Some((true, saves.clone())),
				FileEvent::SaveFailed { saves, .. } => Some((false, saves.clone())),
				_ => None,
			})
			.collect()
	}

	/// A failed comparison with the disk answers no save: the one under way
	/// still gets its own result.
	#[test]
	fn a_failed_comparison_answers_no_save() {
		let mut hub = OldHub::at(VERSION);
		let save = hub.files.save(hub.doc, None, None);
		assert_eq!(answers(&hub.failed(0)), [(false, vec![])]);
		assert_eq!(answers(&hub.saved(save)), [(true, vec![save])]);
	}

	impl OldHub {
		/// The file is at `path` now, for every window.
		fn at_path(&mut self, path: &str) {
			let meta = Meta {
				path:      String::from(path),
				text:      stencil_textbuf::encoding::Meta::default(),
				lossy:     false,
				read_only: false,
				clean:     true,
				restored:  false,
				disk:      Some(Self::DISK),
			};
			self.say(Reply::Meta {
				id: 0,
				handle: Self::HANDLE,
				replica: 1,
				meta,
				version: 0,
				size: 0,
			});
		}

		/// The requests about files sent since the last call.
		fn asked(&self) -> Vec<Request> {
			std::mem::take(&mut *self.sent.lock())
				.into_iter()
				.filter_map(|r| match r {
					crate::daemon::wire::Request::File(r) => Some(r),
					_ => None,
				})
				.collect()
		}

		/// How many saves were sent since the last call.
		fn saves(&self) -> usize {
			let asked = self.asked();
			asked
				.iter()
				.filter(|r| matches!(r, Request::Save { .. }))
				.count()
		}

		/// Answers what the window asked of the file at `to`: it is `path`, left
		/// at `mtime`.
		fn stat(&mut self, to: &str, path: &str, mtime: Option<i64>) -> Vec<FileEvent> {
			let asked = self.asked();
			let id = asked.iter().find_map(|r| match r {
				Request::Stat { id, path } if path == to => Some(*id),
				_ => None,
			});
			let stat = mtime.ok_or(Error::NotFound).map(|mtime| WireStat {
				kind: super::super::wire::EntryKind::File,
				size: Self::DISK.size,
				mtime,
				read_only: false,
			});
			let id = id.unwrap_or_else(|| panic!("{to} not asked for: {asked:?}"));
			self.say(Reply::Stat { id, path: String::from(path), stat })
		}
	}

	/// A Save As ends with its own write, not with another window's write of the
	/// old path.
	#[test]
	fn a_save_as_waits_for_its_own_write() {
		let mut hub = OldHub::at(VERSION);
		let to = Some(PathBuf::from("/w/b.txt"));
		let save = hub.files.save(hub.doc, to, None);
		assert_eq!(answers(&hub.saved(0)), [(true, vec![])]);
		hub.at_path("/w/b.txt");
		assert_eq!(answers(&hub.saved(save)), [(true, vec![save])]);
	}

	/// With an older daemon a Save As is written once the file where it was
	/// asked to is the one just written: through a link, in the home folder, and
	/// not when another window's went to a file of that name elsewhere.
	#[test]
	fn old_daemon_save_as() {
		let mtime = Some(OldHub::DISK.mtime);
		for (to, real) in [("/w/link.txt", "/real/b.txt"), ("~/b.txt", "/home/me/b.txt")] {
			let mut hub = OldHub::at(SAVE_ANSWERS_LEVEL - 1);
			let save = hub.files.save(hub.doc, Some(PathBuf::from(to)), None);
			hub.at_path(real);
			assert_eq!(answers(&hub.saved(0)), [(true, vec![])], "{to}: not known yet");
			assert_eq!(answers(&hub.stat(to, real, mtime)), [(true, vec![save])], "{to}");
		}
		let mut hub = OldHub::at(SAVE_ANSWERS_LEVEL - 1);
		let to = "/w/b.txt";
		let first = hub.files.save(hub.doc, Some(PathBuf::from(to)), None);
		assert_eq!(answers(&hub.failed(0)), [(false, vec![first])]);
		let save = hub.files.save(hub.doc, Some(PathBuf::from(to)), None);
		// Another window's Save As, to a file of the same name.
		hub.at_path("/else/b.txt");
		hub.saved(0);
		assert_eq!(answers(&hub.stat(to, to, None)), []);
		// An older file where it was asked to.
		hub.at_path(to);
		hub.saved(0);
		assert_eq!(answers(&hub.stat(to, to, Some(0))), []);
		hub.saved(0);
		assert_eq!(answers(&hub.stat(to, to, mtime)), [(true, vec![save])]);
	}

	/// An older daemon keeps one save to run next and drops the ones between
	/// without a word: it is asked for one at a time, and every caller gets an
	/// end.
	#[test]
	fn an_older_daemon_leaves_no_save_waiting() {
		let mut hub = OldHub::at(SAVE_ANSWERS_LEVEL - 1);
		assert!(!hub.files.answers_saves(hub.doc));
		let saves: Vec<u64> = (0..3)
			.map(|_| hub.files.save(hub.doc, None, None))
			.collect();
		assert_eq!(hub.saves(), 1);
		assert_eq!(answers(&hub.failed(0)), [(false, vec![saves[0]])]);
		assert_eq!(hub.saves(), 1);
		assert_eq!(answers(&hub.saved(0)), [(true, vec![saves[1]])]);
		assert_eq!(answers(&hub.saved(0)), [(true, vec![saves[2]])]);
		// A Save As not confirmed: the window gives up on it.
		let lost = hub
			.files
			.save(hub.doc, Some(PathBuf::from("/w/b.txt")), None);
		assert_eq!(answers(&hub.saved(0)), [(true, vec![])]);
		assert!(!hub.files.give_up(hub.doc, lost));
		assert_eq!(answers(&hub.files.poll().collect::<Vec<_>>()), [(false, vec![lost])]);
	}

	/// An older daemon keeps the copy of a window that quit, and with it the
	/// text: Don't Save still drops it for good.
	#[test]
	fn dont_save_drops_text_an_older_daemon_keeps_for_a_window_that_quit() {
		let (_dir, path) = fixture("a.txt", "base\n");
		let hub = hub();
		let mut quit = Window::open(&hub, &path);
		quit.type_at(0, "mine ");
		quit.until(|w| w.heard(|e| matches!(e, FileEvent::Edited { ack: true, .. })));
		drop(quit);

		// The updated window. A hub that reads no `leaving` is an older one.
		let (client, sent) = recording(SAVE_ANSWERS_LEVEL - 1, None);
		let (tx, replies) = flume::unbounded();
		let sink = Sink::Values(Arc::new(move |reply| {
			let _ = tx.send(reply);
		}));
		let conn = hub.attach(Access::Edit, sink);
		let mut files = Files::new();
		files.connect(LOCAL, &client);
		let doc = files.open(&FileRef::local(&path), true);
		let ask = || {
			let asked = std::mem::take(&mut *sent.lock());
			for request in asked {
				if let crate::daemon::wire::Request::File(request) = request {
					hub.request(conn, match request {
						Request::Revert { handle, .. } => Request::Revert { handle, leaving: false },
						request => request,
					});
				}
			}
		};
		loop {
			ask();
			let reply = replies
				.recv_timeout(std::time::Duration::from_secs(10))
				.expect("the text");
			client.hear(crate::daemon::wire::Reply::File(reply));
			if files.poll().any(|e| matches!(e, FileEvent::Loaded { .. })) {
				break;
			}
		}
		assert!(files.dirty(doc), "the unsaved text of the window that quit");
		files.discard(doc);
		files.close(doc);
		ask();
		Window::open(&hub, &path).until(|w| w.text() == "base\n");
	}

	/// A save held without a link and sent to a daemon that answers each save is
	/// waited for, however soon the check for older ones comes. An older one is
	/// given its time from when the save was sent.
	#[test]
	fn a_save_held_without_a_link_is_waited_for() {
		for level in [SAVE_ANSWERS_LEVEL, SAVE_ANSWERS_LEVEL - 1] {
			let mut hub = OldHub::at(level);
			hub.say(Reply::Chunk {
				handle: OldHub::HANDLE,
				offset: 0,
				text:   Rope::new(),
				done:   0,
				last:   true,
			});
			hub.files.disconnect(LOCAL);
			let save = hub.files.save(hub.doc, None, None);
			assert!(hub.files.give_up(hub.doc, save), "still to be sent");
			let (client, sent) = recording(level, None);
			hub.files.connect(LOCAL, &client);
			(hub.client, hub.sent) = (client, sent);
			let id = hub.asked().iter().find_map(|r| match r {
				Request::Resume { id, .. } => Some(*id),
				_ => None,
			});
			let id = id.expect("a resume");
			hub.say(Reply::Resumed { id, handle: OldHub::HANDLE, version: 0, saved: None });
			assert_eq!(hub.saves(), 1);
			let answers_each = level == SAVE_ANSWERS_LEVEL;
			assert_eq!(hub.files.give_up(hub.doc, save), !answers_each, "level {level}");
			let ended = answers(&hub.files.poll().collect::<Vec<_>>());
			assert_eq!(ended, [], "level {level}: given up on");
			if answers_each {
				assert_eq!(answers(&hub.saved(save)), [(true, vec![save])]);
			} else {
				assert!(!hub.files.give_up(hub.doc, save));
				let ended = answers(&hub.files.poll().collect::<Vec<_>>());
				assert_eq!(ended, [(false, vec![save])]);
			}
		}
	}

	/// Only a daemon that weighs any file's text is given one back; an older
	/// one's window puts it back over the file itself.
	#[test]
	fn a_files_text_goes_back_to_daemons_that_weigh_it() {
		for (level, weighs) in [(101, false), (102, false), (103, false), (SAVE_ANSWERS_LEVEL, true)]
		{
			let mut hub = OldHub::at(level);
			let hub_of = |n: u64| 5 << HUB_BITS | n;
			let meta = Meta {
				path:      String::from("/w/a.txt"),
				text:      stencil_textbuf::encoding::Meta::default(),
				lossy:     false,
				read_only: false,
				clean:     true,
				restored:  false,
				disk:      Some(OldHub::DISK),
			};
			let chunk =
				|handle| Reply::Chunk { handle, offset: 0, text: Rope::new(), done: 0, last: true };
			let doc = hub.doc;
			hub.say(chunk(OldHub::HANDLE));
			// The buffer of a hub that names its handles.
			for handle in [hub_of(1), hub_of(2)] {
				hub.asked();
				let (client, sent) = recording(level, None);
				hub.files.connect(LOCAL, &client);
				(hub.client, hub.sent) = (client, sent);
				let id = hub.asked().iter().find_map(|r| match r {
					Request::Resume { id, .. } => Some(*id),
					_ => None,
				});
				hub.say(Reply::Meta {
					id: id.expect("a resume"),
					handle,
					replica: 3,
					meta: meta.clone(),
					version: 0,
					size: 0,
				});
				hub.files.keep(doc, Rope::from("mine"));
				hub.asked();
				hub.say(chunk(handle));
				hub.files.settled(doc, true);
				if handle == hub_of(1) {
					hub.files.edit(doc, &ChangeSet::insert(0, 0, "mine"));
				}
			}
			let given = hub
				.asked()
				.iter()
				.any(|r| matches!(r, Request::Recover { .. }));
			assert_eq!((given, hub.files.keeps(doc)), (weighs, weighs), "level {level}");
		}
	}

	/// Text a hub does not weigh goes back over a file without unsaved changes
	/// only, else it opens as a note; over a file changed since, a save asks.
	#[test]
	fn text_a_hub_does_not_weigh_replaces_no_unsaved_text() {
		for clean in [true, false] {
			let mut hub = OldHub::at(SAVE_ANSWERS_LEVEL - 1);
			hub.say(Reply::Meta {
				id:      0,
				handle:  OldHub::HANDLE,
				replica: 1,
				meta:    Meta {
					path: String::from("/w/a.txt"),
					text: stencil_textbuf::encoding::Meta::default(),
					lossy: false,
					read_only: false,
					clean,
					restored: false,
					disk: Some(OldHub::DISK),
				},
				version: 0,
				size:    0,
			});
			assert_eq!(hub.files.puts_back(hub.doc, &Rope::from("mine")), clean);
			let left = hub
				.files
				.poll()
				.any(|e| matches!(e, FileEvent::Draft { .. }));
			assert_eq!(left, !clean, "clean {clean}");
		}
		let mut hub = OldHub::at(SAVE_ANSWERS_LEVEL - 1);
		hub.files.outgrown(hub.doc, OldHub::DISK);
		let save = hub.files.save(hub.doc, None, None);
		assert_eq!(answers(&hub.files.poll().collect::<Vec<_>>()), [(false, vec![save])]);
		assert_eq!(hub.saves(), 0, "written without a question");
		hub.files.save(hub.doc, None, Some(OldHub::DISK.hash));
		assert_eq!(hub.saves(), 1);
	}

	/// A link that goes down takes the answers with it: the saves sent fail.
	#[test]
	fn a_lost_link_ends_the_saves_sent() {
		let mut hub = OldHub::at(VERSION);
		let save = hub.files.save(hub.doc, None, None);
		hub.files.disconnect(LOCAL);
		assert_eq!(answers(&hub.files.poll().collect::<Vec<_>>()), [(false, vec![save])]);
	}

	/// The hub runs every save asked, in order, and answers each to its window.
	#[test]
	fn saves_asked_in_a_row_are_each_answered() {
		let (_dir, path) = fixture("a.txt", "text\n");
		let hub = hub();
		let (mut a, mut b) = (Window::open(&hub, &path), Window::open(&hub, &path));
		a.type_at(0, "new ");
		let other = b.files.save(b.doc, None, None);
		let mut saves: Vec<u64> = (0..2).map(|_| a.files.save(a.doc, None, None)).collect();
		let to = path.with_file_name("b.txt");
		saves.push(a.files.save(a.doc, Some(to.clone()), None));
		let ended = |w: &Window| -> Vec<u64> {
			w.heard
				.iter()
				.filter_map(|e| match e {
					FileEvent::Saved { saves, .. } => Some(saves.clone()),
					_ => None,
				})
				.flatten()
				.collect()
		};
		a.until(|w| ended(w).len() == 3);
		assert_eq!(ended(&a), saves);
		assert_eq!(std::fs::read_to_string(&to).unwrap(), "new text\n");
		b.until(|w| !ended(w).is_empty());
		assert_eq!(ended(&b), [other]);
	}
}
