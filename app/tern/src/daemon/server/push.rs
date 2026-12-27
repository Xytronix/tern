//! Pushing what the panes ask of their user to the phones that gave this
//! host a grant ([`Request::PushGrant`]; see the
//! [module docs](super::super#push)).
//!
//! The loop keeps the grants ([`Store`]) and looks every turn at how the
//! panes' attention changed ([`Daemon::push_due`]): each state a pane
//! entered is noted once where it changes ([`Attention`]), so a turn with
//! nothing new costs one pass over the panes, and none while no phone gave
//! a grant. What the policy decides ([`push::decide`]) is sealed and handed
//! to the sender's thread, whose answers come back as notes
//! ([`Daemon::push_outcome`]).
//!
//! A grant that asks for it has a live surface on its phone too
//! ([`Live`]): the same look posts it what the panes amount to
//! ([`activity::shown`]) whenever that changes, and the policy leaves it
//! the calls it announces. The approvals the panes ask get ids
//! ([`Asks`]); while a surface shows one, a thread collects the answers
//! given there, which the loop opens and gives the pane's program as the
//! approval's own buttons would ([`Daemon::push_answers`]).

use std::{
	collections::BTreeMap,
	path::PathBuf,
	sync::Arc,
	time::{Duration, Instant, SystemTime},
};

use super::{ClientKind, Daemon, Note, Notes, Pane, Reply};
#[cfg(doc)]
use super::{Request, attention::Attention};
use crate::{
	activity::{self, Phase},
	attention::{Answer, AttentionState},
	daemon::{
		identity::{self, Actor},
		push::{
			self, ALERT_LIFE, Asks, Call, Carried, DEFER, Desk, End, Event, Fact, Grant, Heard, Kind,
			Looker, Outcome, Polled, Poller, Post, Push, Seen, Sender, Step, Store, Surface, Told,
			Watch, Watched,
		},
		wire::PushGrant,
	},
};

/// How long an answer that the host's user is gone stands before the system
/// is asked again: one who came back is found within it.
const DESK_EVERY: Duration = Duration::from_secs(1);

/// One grant's live surface on its phone, as the loop keeps it.
struct Live {
	/// How it stands with the gateway and what it was posted.
	surface: Surface,
	/// The calls the policy left to it that the gateway is not known to have
	/// taken: pushed as notifications when it does not take its post.
	owed:    Vec<Owed>,
	/// The ids of the approvals its states were posted with: only those
	/// are answered through this grant, and they go when it goes.
	asked:   Vec<String>,
	/// The connection that handed the grant over last: its phone, while it
	/// is attached.
	conn:    Option<u64>,
	/// Its phone was attached at the last look, and its app in front.
	phone:   (bool, bool),
}

/// A call the policy left to a live surface.
struct Owed {
	/// The notification that tells it otherwise.
	push:   Push,
	/// The number of the first state posted with it, and when the
	/// notification goes instead; `None` before one was.
	posted: Option<(u64, Instant)>,
	/// No state from this number on carries it: the look that found it posted
	/// none, a push that starts a surface left it out, or the state says a turn
	/// finished, which must not alert for a turn that failed. Its notification
	/// goes once its pane's calls before it are told, and only when the gateway
	/// took none of the states already `posted` with it ([`Live::due`]).
	held:   Option<u64>,
	/// When a wait is told though somebody may be watching
	/// ([`Watch::over`]).
	due:    Instant,
	/// A wait the gateway did not take while somebody watches: no state or
	/// notification tells it until they left or `due` came.
	back:   bool,
}

impl Owed {
	/// Whether it is a wait that nothing sent so far may have told.
	fn untold(&self) -> bool {
		self.push.kind == Kind::NeedsYou && self.posted.is_none()
	}
}

impl Live {
	/// The surface of a grant handed over on connection `conn`, running
	/// (`runs`) or not as far as the host knows.
	const fn new(runs: bool, conn: Option<u64>) -> Self {
		Self {
			surface: Surface::new(runs),
			owed: Vec::new(),
			asked: Vec::new(),
			conn,
			phone: (false, false),
		}
	}

	/// Takes the held calls that no unanswered state carries, with no call of
	/// their pane left before them: their notifications are due.
	fn due(&mut self) -> Vec<Owed> {
		let mut before = Vec::new();
		self
			.owed
			.extract_if(.., |owed| {
				let untold = owed.held.is_none() || owed.posted.is_some();
				if untold {
					before.push(owed.push.pane);
				}
				!untold && !before.contains(&owed.push.pane)
			})
			.collect()
	}
}

/// Whether pane `pane` of `panes` still waits as at the last look, nobody
/// having answered it. A wait that began since is the next look's to tell.
fn lasts(panes: &BTreeMap<u64, Pane>, pane: u64) -> bool {
	panes
		.get(&pane)
		.is_some_and(|p| p.attention.calling() == AttentionState::Waiting && !p.attention.turned())
}

/// Whether `owed` holds a wait nobody answered yet for a surface to tell at
/// `now`, `panes` standing as they do and `watch` holding none of it back.
fn waits(owed: &[Owed], panes: &BTreeMap<u64, Pane>, watch: Watch, now: Instant) -> bool {
	owed.iter().any(|Owed { push, held, due, .. }| {
		held.is_none()
			&& push.kind == Kind::NeedsYou
			&& watch.over(*due, now)
			&& lasts(panes, push.pane)
	})
}

/// Whether a state in `phase` tells of `push`: not of a turn that failed when
/// it says that one finished.
fn tells(phase: Phase, push: &Push) -> bool {
	phase != Phase::Finished || push.kind != Kind::Failed
}

/// What `owed` has a surface's next state, in `phase`, carry, `panes` standing
/// as they do.
fn call(owed: &[Owed], phase: Phase, panes: &BTreeMap<u64, Pane>) -> Call {
	owed
		.iter()
		.filter(|owed| owed.held.is_none() && !owed.back && tells(phase, &owed.push))
		.map(|Owed { push, posted, .. }| {
			let state = panes
				.get(&push.pane)
				.map_or(AttentionState::Idle, |p| p.attention.calling());
			match *posted {
				_ if !push.kind.alerts(state) => Call::Silent,
				Some((seq, _)) => Call::Pending { seq },
				None => Call::Alert,
			}
		})
		.reduce(Call::and)
		.unwrap_or(Call::None)
}

/// Whether `call` still calls for the user, `panes` standing as they do: a
/// wait only while its pane waits unanswered.
fn calls(call: &Push, panes: &BTreeMap<u64, Pane>) -> bool {
	call.kind != Kind::NeedsYou
		|| panes
			.get(&call.pane)
			.is_some_and(|p| p.attention.calling() == AttentionState::Waiting)
}

/// The calls `owed` to `grant` that a state posted to its live surface
/// carries, or that wait for its answer: what its sender needs to end it in
/// time for the notifications that tell them otherwise.
fn carried(owed: &[Owed], grant: &Grant, panes: &BTreeMap<u64, Pane>) -> Vec<Carried> {
	owed
		.iter()
		.filter(|owed| calls(&owed.push, panes))
		.filter_map(|Owed { push, posted, .. }| {
			posted.map(|(first, by)| Carried {
				first,
				by: push::falls_back(grant, push.kind).then_some(by),
			})
		})
		.collect()
}

/// The daemon's pushes.
pub(super) struct Pushes {
	/// The grants and what each phone shows.
	store:    Store,
	/// The thread posting to the gateways.
	sender:   Sender,
	/// How the panes stood at the last look.
	watched:  BTreeMap<u64, Watched>,
	/// When a push held back while somebody looked is due, or a wait a live
	/// surface's post did not tell ([`Owed::back`]).
	next:     Option<Instant>,
	/// The panes of the last look: how many, their ids' sum and the sum of
	/// their question numbers. A pane that went since changes it, as ids
	/// are not used twice, and so does an approval asked or answered.
	panes:    Option<(usize, u64, u64)>,
	/// This host's name, as the phones show it.
	host:     String,
	/// The live surfaces, by grant: one per grant that asks for it.
	surfaces: BTreeMap<String, Live>,
	/// The ids of the approvals the panes ask.
	asks:     Asks,
	/// When an approval's id stops taking answers: its buttons leave the
	/// surfaces then.
	ask_due:  Option<Instant>,
	/// The threads collecting the answers given on the surfaces.
	poller:   Poller,
	/// Something the surfaces show changed that no pane's attention tells
	/// (a grant handed over, an approval answered): the next turn looks.
	stale:    bool,
	/// Asks the system how long ago the host's user last touched the
	/// machine ([`Pushes::idle_from`]); `None` asks nobody, and a focused
	/// window stands in for its user.
	idle:     Option<fn() -> Option<Duration>>,
	/// Where the host's user was when the system was last asked, and until
	/// when that stands.
	desk:     Option<(Desk, Instant)>,
}

impl Pushes {
	/// The pushes of a daemon keeping its grants in `file`, its sender and
	/// its poller reporting through `notes`.
	pub(super) fn new(file: Option<PathBuf>, notes: &Arc<Notes>) -> Self {
		let store = Store::open(file);
		let surfaces = store
			.grants()
			.iter()
			.filter(|grant| grant.activity)
			.map(|grant| (grant.grant.clone(), Live::new(grant.live, None)))
			.collect();
		let (sent, polled) = (Arc::clone(notes), Arc::clone(notes));
		Self {
			store,
			sender: Sender::new(move |outcome| {
				sent.send(Note::Push(outcome));
			}),
			watched: BTreeMap::new(),
			next: None,
			panes: None,
			host: identity::hostname(),
			surfaces,
			asks: Asks::default(),
			ask_due: None,
			poller: Poller::new(move |answers| {
				polled.send(Note::Answers(answers));
			}),
			stale: false,
			idle: None,
			desk: None,
		}
	}

	/// Finds the host's user through `idle`, which says how long ago they
	/// last touched the machine: nothing is pushed to a phone while they
	/// are at it with a window open ([`Watch::Here`]).
	pub(super) const fn idle_from(&mut self, idle: fn() -> Option<Duration>) {
		self.idle = Some(idle);
	}

	/// Forgets how the panes stood: the next look is a first one.
	fn reset(&mut self) {
		self.watched.clear();
		self.next = None;
		self.panes = None;
	}
}

/// How long after the Unix epoch `time` is.
fn since_epoch(time: SystemTime) -> Duration {
	time
		.duration_since(SystemTime::UNIX_EPOCH)
		.unwrap_or_default()
}

/// Now, in Unix seconds.
fn unix_now() -> u64 {
	since_epoch(SystemTime::now()).as_secs()
}

/// Now, in Unix milliseconds.
fn unix_ms() -> u64 {
	u64::try_from(since_epoch(SystemTime::now()).as_millis()).unwrap_or(u64::MAX)
}

impl Daemon {
	/// Who client `from` is to the grants it gives, when the network
	/// service authenticated it: only such a client hands this host a
	/// gateway to post to, and only the one that gave a grant changes it.
	fn push_owner(&self, from: u64) -> Option<Actor> {
		self
			.clients
			.get(&from)
			.filter(|c| c.conn.kind == ClientKind::Remote)
			.map(|c| c.conn.identity.actor())
	}

	/// Client `from` hands the host `grant` ([`Request::PushGrant`] `id`):
	/// kept when it comes from a remote client, is well-formed and takes
	/// no other client's place, and answered either way.
	pub(super) fn push_grant(&mut self, from: u64, id: u64, grant: PushGrant) {
		let error = if let Some(owner) = self.push_owner(from) {
			let device = identity::sanitize(&grant.device);
			let first = self.push.store.grants().is_empty();
			let (given, activity) = (grant.grant.clone(), grant.activity);
			match self.push.store.grant(grant, &owner, unix_now()) {
				Ok(gone) => {
					// What hung on a grant that went, or on credentials
					// that changed, goes with it.
					for went in gone.iter().filter(|went| **went != given) {
						self.push_drop(went);
					}
					let replaced = gone.contains(&given);
					if replaced {
						self.push.sender.forget(&given);
					}
					let grants = self.push.store.grants().len();
					tracing::info!(from, %device, grants, activity, "push grant kept");
					// What the panes did before anybody could be told is
					// not news to a phone that asks now.
					if first {
						for pane in self.panes.values_mut() {
							pane.attention.take_entered();
						}
						self.push.reset();
					}
					self.surface_given(from, &given, activity, replaced);
					None
				},
				Err(error) => {
					tracing::warn!(from, %device, %error, "push grant refused");
					Some(error.to_string())
				},
			}
		} else {
			tracing::warn!(from, "push grant from a client that is not remote");
			Some(String::from("only a phone connected to this host may ask it for notifications"))
		};
		self.send(from, &Reply::PushGrant { id, error });
	}

	/// The client that gave grant `grant` handed it over on connection
	/// `from`, asking for its live surface (`activity`) or not, with other
	/// credentials than before (`replaced`) or the same. A surface it asks
	/// for is told how the panes stand at the next look, whatever the
	/// gateway said of the one before: the phone hands its grant over again
	/// when it has a new surface to post to. Credentials that changed leave
	/// nothing of what was sealed, asked or polled with the earlier ones.
	fn surface_given(&mut self, from: u64, grant: &str, activity: bool, replaced: bool) {
		let earlier = self.push.surfaces.remove(grant);
		if replaced || !activity {
			self.push.poller.forget(grant);
		}
		if activity {
			let runs = earlier.as_ref().is_some_and(|live| live.surface.runs());
			let (owed, asked) = earlier
				.filter(|_| !replaced)
				.map_or_default(|live| (live.owed, live.asked));
			let live = Live { owed, asked, ..Live::new(runs, Some(from)) };
			self.push.surfaces.insert(grant.to_owned(), live);
			// The answer to a state posted before says nothing of this one. The
			// answer to an end says whether the calls before it were told.
			if runs && let Some(given) = self.push.store.get(grant) {
				let seq = given.next_shown(unix_ms());
				self.push.store.posted(grant, seq, unix_now());
			}
		} else if !replaced && let Some(live) = earlier {
			// No answer is heard any more that its held calls could go after.
			let held = live
				.owed
				.into_iter()
				.filter(|owed| owed.held.is_some() && owed.posted.is_none())
				.collect();
			self.fall_back(grant, held, unix_now(), Instant::now());
		}
		self.asks_kept();
		self.push.stale = true;
	}

	/// Client `from` takes grant `grant` back ([`Request::PushRevoke`]):
	/// forgotten when that client gave it.
	pub(super) fn push_revoke(&mut self, from: u64, grant: &str) {
		let Some(owner) = self.push_owner(from) else {
			tracing::warn!(from, "push revoke from a client that is not remote");
			return;
		};
		match self.push.store.revoke(grant, &owner) {
			Ok(true) => {
				self.push_gone(grant);
				tracing::info!(from, "push grant revoked");
			},
			Ok(false) => {},
			Err(error) => tracing::warn!(from, %error, "push revoke refused"),
		}
	}

	/// Client `from`'s app came to the front or left it
	/// ([`Request::Presence`]).
	pub(super) fn presence(&mut self, from: u64, active: bool) {
		if let Some(client) = self.clients.get_mut(&from) {
			client.away = !active;
		}
	}

	/// Client `from` said something at `now`: when it is a phone whose
	/// live surface's state waits to be posted again, its token may have
	/// reached the gateway by now.
	pub(super) fn push_heard(&mut self, from: u64, now: Instant) {
		for live in self.push.surfaces.values_mut() {
			if live.conn == Some(from) {
				live.surface.heard(now);
			}
		}
	}

	/// Drops everything that hangs on grant `grant`, which went or is
	/// about to: what waits to be posted with it (notifications and its
	/// live surface's states), its surface with the calls left to it and
	/// the questions it was shown, and the poll for its answers.
	fn push_drop(&mut self, grant: &str) {
		self.push.sender.forget(grant);
		self.push.surfaces.remove(grant);
		self.push.poller.forget(grant);
		self.asks_kept();
	}

	/// Forgets the ids of the approvals no surface is left to show: with
	/// the last surface gone nothing answers them.
	fn asks_kept(&mut self) {
		if self.push.surfaces.is_empty() {
			self.push.asks = Asks::default();
			self.push.ask_due = None;
		}
	}

	/// Grant `grant` left the store: drops everything that hangs on it
	/// ([`Daemon::push_drop`]) and saves.
	fn push_gone(&mut self, grant: &str) {
		self.push_drop(grant);
		self.push.store.flush();
		if self.push.store.grants().is_empty() {
			self.push.reset();
		}
	}

	/// The attached clients that show panes, as the policy sees them.
	fn lookers(&self) -> impl Iterator<Item = Looker> {
		let focused = self.windows.focused;
		self
			.clients
			.iter()
			.filter(|(_, c)| c.conn.ready && !c.key.closed && c.conn.kind.is_window())
			.map(move |(&conn, c)| Looker {
				remote:  c.conn.kind == ClientKind::Remote,
				focused: focused == Some(conn),
				away:    c.away,
			})
	}

	/// Where the host's user is at `now`. The system is not asked again
	/// while they are known to be at the machine, and once in
	/// [`DESK_EVERY`] otherwise.
	fn desk(&mut self, now: Instant) -> Desk {
		let Some(idle) = self.push.idle else {
			return Desk::Unknown;
		};
		if let Some((desk, fresh)) = self.push.desk
			&& now < fresh
		{
			return desk;
		}
		let desk = Desk::of(idle(), now);
		let fresh = match desk {
			Desk::Here { until } => until,
			Desk::Away | Desk::Unknown => now + DESK_EVERY,
		};
		self.push.desk = Some((desk, fresh));
		desk
	}

	/// Who may see the panes ask at `now` ([`push::watch`]).
	fn watch(&mut self, now: Instant) -> Watch {
		let lookers: Vec<Looker> = self.lookers().collect();
		// Only a window on the host makes its user count.
		let desk = if lookers.iter().any(|looker| !looker.remote) {
			self.desk(now)
		} else {
			Desk::Unknown
		};
		push::watch(&lookers, desk)
	}

	/// Whether the phone that handed a grant over on connection `conn` is
	/// attached, and whether its app is in front.
	fn phone(&self, conn: Option<u64>) -> (bool, bool) {
		let phone = conn
			.and_then(|conn| self.clients.get(&conn))
			.filter(|c| c.conn.ready && !c.key.closed);
		(phone.is_some(), phone.is_some_and(|c| !c.away))
	}

	/// Pushes what the panes' changes since the last call ask for at `now`,
	/// and what was held back until now or until whoever watched left, and
	/// posts the live surfaces what the panes amount to when that changed or
	/// their time came. Runs every loop turn.
	pub(super) fn push_due(&mut self, now: Instant) {
		if self.push.store.grants().is_empty() {
			return;
		}
		let mut turned = false;
		let mut panes = (0, 0_u64, 0_u64);
		for (&id, pane) in self.panes.iter().filter(|(_, p)| p.shadow.is_none()) {
			turned |= pane.attention.turned();
			panes = (
				panes.0 + 1,
				panes.1.wrapping_add(id),
				panes.2.wrapping_add(pane.attention.question()),
			);
		}
		// Somebody holds back a push: whether they still do.
		let watch = self.push.next.is_some().then(|| self.watch(now));
		let due = self
			.push
			.next
			.is_some_and(|at| at <= now || watch == Some(Watch::Nobody));
		let live = self.push.stale
			|| self.push.ask_due.is_some_and(|at| at <= now)
			|| self.push.surfaces.values().any(|live| {
				live.surface.next().is_some_and(|at| at <= now) || live.phone != self.phone(live.conn)
			});
		if !turned && !due && !live && self.push.panes == Some(panes) {
			return;
		}
		self.push.stale = false;
		let facts: Vec<Fact> = self
			.panes
			.iter_mut()
			.filter(|(_, p)| p.shadow.is_none())
			.map(|(&pane, p)| Fact {
				pane,
				label: p.label(),
				state: p.attention.calling(),
				message: p.attention.message().to_owned(),
				entered: p.attention.take_entered(),
			})
			.collect();
		let watch = watch.unwrap_or_else(|| self.watch(now));
		let phones: Vec<(bool, bool)> = self
			.push
			.surfaces
			.values()
			.map(|live| self.phone(live.conn))
			.collect();
		let mut announced = Vec::new();
		for ((grant, live), phone) in self.push.surfaces.iter_mut().zip(phones) {
			// A wait that ended or gave way to another is told no more: the
			// policy tells the next.
			live.owed.retain(|Owed { push, .. }| {
				push.kind != Kind::NeedsYou
					|| facts
						.binary_search_by_key(&push.pane, |fact| fact.pane)
						.is_ok_and(|at| {
							facts[at].entered.is_empty() && facts[at].state == AttentionState::Waiting
						})
			});
			let left = live.phone.0 && !phone.0;
			live.phone = phone;
			// A wait nothing told yet goes once whoever watched left, and is
			// tried again once its phone did: a push may start a surface then.
			let mut again = false;
			for owed in live.owed.iter_mut().filter(|owed| owed.untold()) {
				let back = !watch.over(owed.due, now);
				again |= !back && (owed.back || left);
				owed.back = back;
			}
			if again {
				announced.push(grant.clone());
			}
		}
		// The surfaces that tell their phones what the panes ask.
		let telling: Vec<&str> = self
			.push
			.surfaces
			.iter()
			.filter(|(_, live)| live.surface.announces(live.phone.1))
			.map(|(grant, _)| grant.as_str())
			.collect();
		let decision =
			push::decide(&self.push.watched, &facts, watch, self.push.store.grants(), &telling, now);
		let at = unix_now();
		for told in &decision.pushes {
			self.notify(told, at, now);
		}
		for (grant, pane) in &decision.forgotten {
			self.push.store.forget(grant, *pane);
		}
		// Whoever comes back before it is told holds a wait back as long as one
		// that begins then; one they had their time for goes.
		let due = if watch == Watch::Nobody {
			now + DEFER
		} else {
			now
		};
		for call in decision.announced {
			if let Some(live) = self.push.surfaces.get_mut(&call.grant) {
				announced.push(call.grant.clone());
				// A pane's newer call stands for its older one, but for a failure
				// yet to be told, which outlasts what the pane does next.
				live.owed.retain(|Owed { push, .. }| {
					push.pane != call.pane || (push.kind == Kind::Failed && call.kind != Kind::Failed)
				});
				live
					.owed
					.push(Owed { push: call, posted: None, held: None, due, back: false });
			}
		}
		self.push.next = decision.next;
		self.surfaces_due(&announced, watch, at, now);
		self.push.store.flush();
		self.push.watched = decision.watched;
		self.push.panes = Some(panes);
	}

	/// Hands the notification `told` to the sender at `now` (`at` in Unix
	/// seconds) and notes what its grant's phone shows from now on.
	fn notify(&mut self, told: &Push, at: u64, now: Instant) {
		let Some(grant) = self.push.store.get(&told.grant) else {
			return;
		};
		let (pane, kind, seq) = (told.pane, told.kind.as_str(), told.seq);
		match push::message(grant, told, &self.push.host, at, now) {
			Ok(message) => {
				tracing::debug!(pane, kind, seq, device = %grant.device, "pushing");
				self.push.sender.post(message);
			},
			Err(error) => tracing::warn!(pane, kind, %error, "cannot seal a push"),
		}
		self.push.store.pushed(told, at);
	}

	/// Posts each live surface what the panes amount to at `now` (`at` in
	/// Unix seconds) when that changed, when the policy left it a call
	/// (the grants in `announced`) or when its time came, `watch` holding waits
	/// back.
	fn surfaces_due(&mut self, announced: &[String], watch: Watch, at: u64, now: Instant) {
		if self.push.surfaces.is_empty() {
			return;
		}
		let asks = &mut self.push.asks;
		let panes: Vec<activity::Pane> = self
			.panes
			.iter()
			.filter(|(_, p)| p.shadow.is_none())
			.map(|(&pane, p)| {
				let state = p.attention.calling();
				let label = p.label();
				// An answered question is asked no more.
				let message = if state == p.attention.state() {
					p.attention.message().to_owned()
				} else {
					String::new()
				};
				let since = since_epoch(p.attention.began()).as_secs();
				let elapsed_s = u32::try_from(at.saturating_sub(since)).unwrap_or(u32::MAX);
				let snap = crate::agent_snapshot::snapshot(
					p.term.screen(),
					&p.program,
					&label,
					state == AttentionState::Finished,
					elapsed_s,
				);
				// Only this host gives a question the id an answer names.
				let ask = match p.attention.prompt() {
					Some(prompt) if prompt.answerable() => {
						asks.ask(pane, p.attention.question(), prompt, at, push::mint)
					},
					Some(prompt) => Some(activity::Ask {
						id:      String::new(),
						kind:    prompt.kind,
						text:    prompt.text.clone(),
						short:   prompt.short.clone(),
						detail:  prompt.detail.clone(),
						scopes:  false,
						options: Vec::new(),
						expires: None,
					}),
					None if state == AttentionState::Waiting && !message.is_empty() => {
						let kind = match p.term.screen().status().current().and_then(|r| r.blocker) {
							Some(stencil_term::status::Blocker::Question) => {
								crate::attention::AskKind::Question
							},
							_ => crate::attention::AskKind::Permission,
						};
						let text = crate::agent_snapshot::summarize_question(&message, 96);
						let short = crate::agent_snapshot::short_question(kind.as_str(), &text);
						Some(activity::Ask {
							id: String::new(),
							kind,
							text,
							short,
							detail: None,
							scopes: false,
							options: Vec::new(),
							expires: None,
						})
					},
					None => None,
				};
				activity::Pane {
					label,
					state,
					message,
					since,
					ask,
					app: snap.app,
					vendor: snap.vendor,
					model: snap.model,
					title: snap.title,
					step: snap.step,
					progress: snap.progress,
					tokens: snap.tokens,
					subs: snap.subs,
					done: snap.done.map(activity::Done::from),
				}
			})
			.collect();
		let asking = &self.panes;
		asks.keep(|pane| {
			asking.get(&pane).is_some_and(|p| {
				p.attention
					.prompt()
					.is_some_and(crate::attention::Prompt::answerable)
			})
		});
		self.push.ask_due = asks
			.expires(at)
			.map(|expires| now + Duration::from_secs(expires - at));
		let shown = activity::shown(&panes);
		let grants: Vec<String> = self.push.surfaces.keys().cloned().collect();
		for grant in grants {
			let Some(live) = self.push.surfaces.get_mut(&grant) else {
				continue;
			};
			let (attached, front) = live.phone;
			if front {
				// Its app shows the panes and what they ask by itself.
				live.owed.clear();
			}
			let seen = Seen {
				shown: shown.as_ref(),
				front,
				attached,
				announced: announced.contains(&grant),
				call: shown
					.as_ref()
					.map_or(Call::None, |shown| call(&live.owed, shown.phase, &self.panes)),
				waits: waits(&live.owed, &self.panes, watch, now),
				now,
			};
			let post = live.surface.look(&seen);
			// The calls left to it at this look go with the state it posts, and
			// an end carries none.
			if post.as_ref().is_none_or(|post| post.event == Event::End) {
				for owed in live
					.owed
					.iter_mut()
					.filter(|owed| owed.posted.is_none() && !owed.back)
				{
					owed.held.get_or_insert(0);
				}
			}
			let back = live.owed.iter().filter(|owed| owed.back);
			if let Some(next) = back.map(|owed| watch.next(owed.due)).min() {
				self.push.next = Some(self.push.next.map_or(next, |at| at.min(next)));
			}
			if let Some(post) = post {
				self.post_surface(&grant, &post, at, now);
			}
			self.held_due(&grant, at, now);
			self.surface_settled(&grant);
		}
	}

	/// Hands `post` for grant `grant`'s live surface to the sender at `now`
	/// (`at` in Unix seconds), for no longer than the calls it carries may
	/// wait ([`carried`]). One that starts the surface tells of the waits
	/// alone: the turns that ended go as notifications first, but for those an
	/// unanswered state carries, which wait for its answer. All calls do when it
	/// cannot be sealed.
	fn post_surface(&mut self, grant: &str, post: &Post, at: u64, now: Instant) {
		let Some(given) = self.push.store.get(grant) else {
			return;
		};
		let seq = given.next_shown(unix_ms());
		if post.event == Event::Start
			&& let Some(live) = self.push.surfaces.get_mut(grant)
		{
			for owed in &mut live.owed {
				if owed.push.kind != Kind::NeedsYou {
					// The states before this one still tell it when one is taken.
					owed.held.get_or_insert(seq);
				}
				// It shows every wait, also one held back.
				owed.back = false;
			}
			self.held_due(grant, at, now);
		}
		let Some(given) = self.push.store.get(grant) else {
			return;
		};
		let calls = match self.push.surfaces.get_mut(grant) {
			Some(live) if post.event != Event::End => {
				for owed in live
					.owed
					.iter_mut()
					.filter(|owed| owed.held.is_none() && !owed.back)
				{
					if tells(post.shown.phase, &owed.push) {
						owed.posted.get_or_insert((seq, now + ALERT_LIFE));
					} else {
						owed.held = Some(seq);
					}
				}
				carried(&live.owed, given, &self.panes)
			},
			_ => Vec::new(),
		};
		match push::surface_message(given, post, calls, seq, &self.push.host, at, now) {
			Ok(message) => {
				let (event, call) = (post.event.as_str(), post.call);
				tracing::debug!(event, seq, ?call, device = %given.device, "posting a live surface");
				self.push.sender.post(message);
				self.push.store.posted(grant, seq, at);
				if let Some(live) = self.push.surfaces.get_mut(grant) {
					// What its phone may answer: the questions still open
					// among those it was shown, and this one.
					let asks = &self.push.asks;
					live.asked.retain(|id| asks.of(id, at).is_some());
					if let Some(ask) = &post.shown.ask
						&& ask.answerable()
						&& !live.asked.contains(&ask.id)
					{
						live.asked.push(ask.id.clone());
					}
				}
			},
			Err(error) => {
				tracing::warn!(%error, "cannot seal a live surface's state");
				let owed = self
					.push
					.surfaces
					.get_mut(grant)
					.map_or_default(|live| std::mem::take(&mut live.owed));
				self.fall_back(grant, owed, at, now);
			},
		}
	}

	/// Grant `grant`'s live surface stands anew: the file says whether it
	/// runs, and its answers are collected while it shows a question.
	fn surface_settled(&mut self, grant: &str) {
		let Some(live) = self.push.surfaces.get(grant) else {
			return;
		};
		let runs = live.surface.runs();
		let asks = runs
			&& live
				.surface
				.posted()
				.is_some_and(|shown| shown.ask.as_ref().is_some_and(activity::Ask::answerable));
		self.push.store.surface(grant, runs);
		match self.push.store.get(grant) {
			Some(given) if asks => self.push.poller.poll(given),
			_ => self.push.poller.stop(grant),
		}
	}

	/// The gateway took no state with the calls `owed`, which were left to
	/// grant `grant`'s live surface: those its grant asks to be pushed go as
	/// notifications at `now` (`at` in Unix seconds) after all, a wait only
	/// while its pane still waits unanswered. A wait that none tells, as its
	/// grant asks for none or somebody watches, stays left to the surface.
	fn fall_back(&mut self, grant: &str, owed: Vec<Owed>, at: u64, now: Instant) {
		if owed.is_empty() {
			return;
		}
		let watch = self.watch(now);
		for mut owed in owed {
			let Some(given) = self.push.store.get(grant) else {
				return;
			};
			let asked = push::falls_back(given, owed.push.kind);
			if owed.push.kind == Kind::NeedsYou {
				if !lasts(&self.panes, owed.push.pane) {
					continue;
				}
				owed.back = !watch.over(owed.due, now);
				if (owed.back || !asked)
					&& let Some(live) = self.push.surfaces.get_mut(grant)
				{
					if owed.back {
						let next = watch.next(owed.due);
						self.push.next = Some(self.push.next.map_or(next, |at| at.min(next)));
					}
					live.owed.push(Owed { posted: None, held: None, ..owed });
					continue;
				}
			}
			if !asked {
				continue;
			}
			let mut call = owed.push;
			call.seq = given.seq + 1;
			self.notify(&call, at, now);
		}
	}

	/// Pushes the calls held for grant `grant` that wait for no other any more
	/// ([`Live::due`]) as notifications at `now` (`at` in Unix seconds).
	fn held_due(&mut self, grant: &str, at: u64, now: Instant) {
		let due = self.push.surfaces.get_mut(grant).map_or_default(Live::due);
		self.fall_back(grant, due, at, now);
	}

	/// Milliseconds from `now` until the next look is due though no pane
	/// changes ([`Daemon::push_due`]): a push held back while somebody
	/// watched, a live surface's state to post again or its end, an
	/// approval's buttons to take back; `None` while none is.
	pub(super) fn push_wait(&self, now: Instant) -> Option<i32> {
		let next = self
			.push
			.surfaces
			.values()
			.filter_map(|live| live.surface.next())
			.chain(self.push.next)
			.chain(self.push.ask_due)
			.min()?;
		let left = next.saturating_duration_since(now).as_millis();
		Some(i32::try_from(left).unwrap_or(i32::MAX))
	}

	/// The sender's thread says what became of a message.
	pub(super) fn push_outcome(&mut self, outcome: &Outcome) {
		let Outcome { grant, told, end } = outcome;
		let kind = told.as_str();
		let device = self
			.push
			.store
			.get(grant)
			.map_or_default(|g| g.device.clone());
		if let End::Forget(status) = *end {
			if self.push.store.remove(grant) {
				self.push_gone(grant);
				tracing::info!(%device, status, "the push gateway dropped a grant; forgotten");
			}
			return;
		}
		match *told {
			Told::Notify(_) => match *end {
				End::Sent => tracing::debug!(%device, kind, "push sent"),
				End::Expired => {
					tracing::debug!(%device, kind, "the push gateway did not take a push in time");
				},
				End::Refused(status) => {
					tracing::warn!(%device, kind, status, "the push gateway refused a push");
				},
				// The grant went above; a notification has no surface.
				End::Forget(_) | End::Missing | End::Gone | End::Superseded => {},
			},
			Told::Surface { event, seq } => {
				tracing::debug!(%device, kind, seq, ?end, "a live surface's post ended");
				self.surface_answered(grant, event, seq, *end);
			},
		}
	}

	/// The gateway answered the post numbered `seq` of grant `grant`'s
	/// live surface, an `event`, with `end`: the surface stands as the
	/// answer to its newest post says. The calls a post it took carried are
	/// told, and an end carries none; the others wait for a newer post's
	/// answer, are pushed as notifications instead, or are carried by the push
	/// that starts a surface on a phone that runs none. A wait goes neither way
	/// while somebody watches ([`Daemon::fall_back`]). The calls held for one
	/// that is told go after it, and so do those a start left out once the
	/// answer to the end before it says that no state told them.
	fn surface_answered(&mut self, grant: &str, event: Event, seq: u64, end: End) {
		let now = Instant::now();
		let at = unix_now();
		let latest = self
			.push
			.store
			.get(grant)
			.is_some_and(|given| given.shown_seq == seq);
		let Some(conn) = self.push.surfaces.get(grant).map(|live| live.conn) else {
			return;
		};
		let (attached, _) = self.phone(conn);
		// The host's user may have come back since the post: that they were
		// gone a moment ago is not enough to light up their phone.
		self
			.push
			.desk
			.take_if(|(desk, _)| !matches!(desk, Desk::Here { .. }));
		let watch = self.watch(now);
		let Some(live) = self.push.surfaces.get_mut(grant) else {
			return;
		};
		if end == End::Sent && event != Event::End {
			live.owed.retain(|owed| {
				owed.posted.is_none_or(|(first, _)| first > seq)
					|| owed.held.is_some_and(|from| from <= seq)
			});
		}
		// Every state before this one was answered or is posted no more: none
		// told what is left of the calls this one does not carry.
		for owed in &mut live.owed {
			if owed.held.is_some_and(|from| from <= seq) {
				owed.posted = None;
			}
		}
		if event == Event::End {
			// Every state before an end was answered or is posted no more, and
			// this comes ahead of the answer to a start after it.
			for owed in live.owed.iter_mut().filter(|owed| owed.held.is_some()) {
				owed.posted = owed.posted.filter(|&(first, _)| first > seq);
			}
		}
		let waits = waits(&live.owed, &self.panes, watch, now);
		match live
			.surface
			.answered(event, end, latest, attached, waits, now)
		{
			Step::Nothing | Step::Told => {},
			Step::FallBack => {
				let owed = std::mem::take(&mut live.owed);
				self.fall_back(grant, owed, at, now);
			},
			Step::Start => {
				// This was the newest state's answer: none is left to tell them.
				for owed in &mut live.owed {
					if owed.push.kind != Kind::NeedsYou {
						owed.posted = None;
					}
				}
				// The look finds the panes, and who watches them, as they are now.
				self.push.stale = true;
				self.push_due(now);
				return;
			},
		}
		self.held_due(grant, at, now);
		self.surface_settled(grant);
		self.push.store.flush();
	}

	/// A poll brought the answers given on grant `polled.grant`'s live
	/// surface. Each is opened with the grant's key and given to the
	/// program of the pane whose question it names, as the approval's own
	/// buttons would ([`crate::attention::Approval::event`]), when that
	/// grant's surface was shown the question, it is the approval the pane
	/// waits on right now and its id still takes an answer; anything else
	/// is dropped.
	pub(super) fn push_answers(&mut self, polled: &Polled) {
		let Polled { grant, heard } = polled;
		let device = self
			.push
			.store
			.get(grant)
			.map_or_default(|g| g.device.clone());
		let answers = match heard {
			Heard::Answers(answers) => answers,
			Heard::Forget(status) => {
				if self.push.store.remove(grant) {
					self.push_gone(grant);
					tracing::info!(%device, status, "the push gateway dropped a grant; forgotten");
				}
				return;
			},
			Heard::Later(_) => return,
		};
		let at = unix_now();
		for sealed in answers {
			let opened = self
				.push
				.store
				.get(grant)
				.and_then(|given| push::reply(given, sealed));
			let Some(reply) = opened else {
				tracing::debug!(%device, "an answer that does not open as its grant's; dropped");
				continue;
			};
			let Some(answer) = Answer::of(&reply.answer) else {
				tracing::debug!(%device, "an answer that says nothing known; dropped");
				continue;
			};
			let shown = self
				.push
				.surfaces
				.get(grant)
				.is_some_and(|live| live.asked.contains(&reply.ask));
			if !shown {
				tracing::debug!(%device, "an answer to a question its grant was not shown; dropped");
				continue;
			}
			let Some((pane, question)) = self.push.asks.of(&reply.ask, at) else {
				tracing::debug!(%device, "an answer to a question nobody asks any more; dropped");
				continue;
			};
			let asked = self.panes.get_mut(&pane).and_then(|p| {
				let prompt = p.attention.prompt()?.clone();
				(p.attention.question() == question).then_some((p, prompt))
			});
			let Some((p, prompt)) = asked else {
				tracing::debug!(%device, pane, "an answer to a question its pane left; dropped");
				continue;
			};
			let events = prompt.events(answer);
			if events.is_empty() {
				tracing::debug!(%device, pane, answer = answer.as_str(), "an answer does not apply to this prompt; dropped");
				continue;
			}
			// As a window's input does: it answers what the pane waited
			// with, and reaches the program through its terminal.
			p.attention.answered();
			p.attention.resolve();
			p.attention.acted(Instant::now());
			for event in events {
				p.term.respond(|screen| screen.surface_event(&event));
			}
			// One answer per question: its buttons leave the surfaces.
			self.push.asks.spend(pane);
			self.push.stale = true;
			let answer = answer.as_str();
			tracing::info!(%device, pane, answer, "an approval answered on a phone's live surface");
		}
	}
}

#[cfg(test)]
mod tests {
	use std::{io::BufReader, net::TcpListener};

	use flume::Receiver;
	use parking_lot::Mutex;
	use stencil_encoding::base64::{Engine as _, URL_SAFE_NO_PAD};

	use super::{
		super::{
			Wakeup,
			tests::{
				fed_pane, heard,
				push::{
					ASKS, BLOCKED, CLEAR, DONE, IDLE, WAIT, WORKING, ago, asking, daemon, grant,
					heard_as, held_gateway, idle, live, live_gateway, next_post, nothing_more, notified,
					outcome, phone, request_of, respond, said, surface_post, surfaced, told_as,
				},
				welcomed, written,
			},
		},
		*,
	};
	use crate::daemon::wire::Request;

	/// A gateway on this machine answering each post with the next of
	/// `statuses`: its URL, and what it was asked (the request line, the
	/// `Authorization` header and the body) on the receiver.
	fn gateway(statuses: Vec<u16>) -> (String, Receiver<(String, String, String)>) {
		let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
		let url = format!("http://{}", listener.local_addr().expect("its address"));
		let (tx, rx) = flume::unbounded();
		stencil_thread::Builder::new("test-push-gateway", stencil_thread::Qos::User)
			.spawn(move || {
				for status in statuses {
					let Ok((stream, _)) = listener.accept() else {
						return;
					};
					let mut reader = BufReader::new(stream);
					let request = request_of(&mut reader);
					respond(&mut reader, status, 60, "{}");
					let _ = tx.send(request);
				}
			})
			.expect("the gateway's thread");
		(url, rx)
	}

	/// Applies the notes other threads send `daemon`, up to and with the
	/// next answers a poll brought.
	fn answered(daemon: &mut Daemon, wakeup: &Wakeup) {
		loop {
			let note = wakeup.rx.recv_timeout(WAIT).expect("the poller's note");
			let polled = matches!(note, Note::Answers(_));
			daemon.note(note);
			if polled {
				return;
			}
		}
	}

	/// The `action` events written to a pane's program since the last call.
	fn actions(typed: &Receiver<Vec<u8>>) -> Vec<serde_json::Value> {
		let written: Vec<u8> = typed.try_iter().flatten().collect();
		String::from_utf8_lossy(&written)
			.split("\x1b_tsp;e;")
			.skip(1)
			.filter_map(|event| event.split("\x1b\\").next())
			.filter_map(|json| serde_json::from_str::<serde_json::Value>(json).ok())
			.filter(|event| event["ev"] == "action")
			.collect()
	}

	#[test]
	fn only_a_client_the_network_service_authenticated_gives_and_takes_grants() {
		let (_wakeup, mut daemon) = daemon();
		let window = welcomed(&mut daemon, 1);
		let other = phone(&mut daemon, 3, "mallory@github");
		let phone = phone(&mut daemon, 2, "alice@github");
		let given = grant("https://push.stencil.so");

		daemon.note(Note::Request(1, Request::PushGrant { id: 5, grant: given.clone() }));
		assert!(matches!(&heard(&window)[..], [Reply::PushGrant { id: 5, error: Some(_) }]));
		assert!(daemon.push.store.grants().is_empty());

		let plain = grant("http://push.stencil.so");
		daemon.note(Note::Request(2, Request::PushGrant { id: 6, grant: plain }));
		assert!(matches!(&heard(&phone)[..], [Reply::PushGrant { id: 6, error: Some(_) }]));
		assert!(daemon.push.store.grants().is_empty());

		daemon.note(Note::Request(2, Request::PushGrant { id: 7, grant: given.clone() }));
		assert_eq!(heard(&phone), [Reply::PushGrant { id: 7, error: None }]);
		assert_eq!(daemon.push.store.grants().len(), 1);

		// Another phone knows the grant's id: it neither takes it over nor
		// takes it away.
		heard(&other);
		let theirs = PushGrant { device: String::from("Mallory’s"), ..given.clone() };
		daemon.note(Note::Request(3, Request::PushGrant { id: 8, grant: theirs }));
		assert!(matches!(&heard(&other)[..], [Reply::PushGrant { id: 8, error: Some(_) }]));
		daemon.note(Note::Request(3, Request::PushRevoke { grant: given.grant.clone() }));
		let kept = daemon
			.push
			.store
			.get(&given.grant)
			.map(|g| g.device.as_str());
		assert_eq!(kept, Some(given.device.as_str()));

		daemon.note(Note::Request(1, Request::PushRevoke { grant: given.grant.clone() }));
		assert_eq!(daemon.push.store.grants().len(), 1, "a window on the host revokes nothing");
		daemon.note(Note::Request(2, Request::PushRevoke { grant: given.grant }));
		assert!(daemon.push.store.grants().is_empty());
	}

	#[test]
	fn a_wait_nobody_looks_at_reaches_the_gateway_sealed_and_a_gone_phones_grant_is_forgotten() {
		let (url, asked) = gateway(vec![202, 410]);
		let (wakeup, mut daemon) = daemon();
		let phone = phone(&mut daemon, 2, "alice@github");
		let given = grant(&url);
		daemon.note(Note::Request(2, Request::PushGrant { id: 1, grant: given.clone() }));
		assert_eq!(heard(&phone), [Reply::PushGrant { id: 1, error: None }]);
		fed_pane(&mut daemon, 7, "");
		let now = Instant::now();

		// The phone's app is in front: its user may answer there.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(daemon.push_wait(now), Some(30_000));
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		assert_eq!(daemon.push_wait(now), None);

		// It leaves while the next wait is held back: pushed at once.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(daemon.push_wait(now), Some(30_000));
		daemon.note(Note::Request(2, Request::Presence { active: false }));
		daemon.push_due(now);
		assert_eq!(daemon.push_wait(now), None);
		let (request, authorization, body) = asked.recv_timeout(WAIT).expect("a post");
		assert_eq!(request, format!("POST /v1/grants/{}/notify HTTP/1.1", given.grant));
		assert_eq!(authorization, format!("Bearer {}", given.secret));
		let body: serde_json::Value = serde_json::from_str(&body).expect("JSON");
		let id = format!("{}.pane-7", given.grant);
		assert_eq!(body["id"].as_str(), Some(id.as_str()));
		assert_eq!(
			(body["kind"].as_str(), body["priority"].as_str()),
			(Some("needs-you"), Some("high"))
		);
		assert!(
			body["ttl_s"]
				.as_u64()
				.is_some_and(|ttl| (3590..=3600).contains(&ttl)),
			"{body}"
		);
		let sealed = body["sealed"].as_str().expect("a sealed text");
		let said = push::opened(&given.key, &given.grant, &id, Kind::NeedsYou, sealed)
			.expect("it opens under the phone's key");
		assert_eq!((said["seq"].as_u64(), said["pane"].as_u64()), (Some(1), Some(7)));
		assert_eq!(said["title"].as_str(), Some("test"));
		assert_eq!(said["body"].as_str(), Some("Waiting for you: Allow edit?"));
		assert_eq!(said["host"].as_str(), Some(identity::hostname().as_str()));
		outcome(&mut daemon, &wakeup);
		assert_eq!(daemon.push.store.grants().len(), 1, "the gateway took it");

		// The wait ends: the notification is taken back. The gateway says
		// the phone is gone, and so is its grant.
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		let (_, _, body) = asked.recv_timeout(WAIT).expect("a post");
		assert!(body.contains(r#""kind":"clear""#), "{body}");
		outcome(&mut daemon, &wakeup);
		assert!(daemon.push.store.grants().is_empty());
	}

	#[test]
	fn a_user_at_the_host_keeps_a_wait_from_their_phone_until_they_are_gone() {
		let (url, asked) = gateway(vec![202]);
		let (_wakeup, mut daemon) = daemon();
		daemon.push.idle_from(idle);
		let phone = phone(&mut daemon, 2, "alice@github");
		let given = grant(&url);
		daemon.note(Note::Request(2, Request::PushGrant { id: 1, grant: given.clone() }));
		assert_eq!(heard(&phone), [Reply::PushGrant { id: 1, error: None }]);
		daemon.note(Note::Request(2, Request::Presence { active: false }));
		// A window is open on the host, which they touched twenty seconds
		// ago: it never had the focus.
		let _window = welcomed(&mut daemon, 3);
		IDLE.set(Some(Duration::from_secs(20)));
		fed_pane(&mut daemon, 7, "");
		let now = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(daemon.push_wait(now), Some(40_000), "until they may be gone");

		// Its thirty seconds are over, and they touched the host again.
		IDLE.set(Some(Duration::from_secs(5)));
		let later = now + Duration::from_secs(40);
		daemon.push_due(later);
		assert_eq!(daemon.push_wait(later), Some(55_000));
		assert!(asked.try_recv().is_err(), "the host tells them itself");

		// A minute without a touch: their phone hears.
		IDLE.set(Some(Duration::from_mins(1)));
		let gone = later + Duration::from_secs(55);
		daemon.push_due(gone);
		assert_eq!(daemon.push_wait(gone), None);
		let (request, _, body) = asked.recv_timeout(WAIT).expect("a post");
		assert_eq!(request, format!("POST /v1/grants/{}/notify HTTP/1.1", given.grant));
		let body: serde_json::Value = serde_json::from_str(&body).expect("JSON");
		assert_eq!(body["kind"].as_str(), Some("needs-you"));
	}

	#[test]
	fn a_wait_kept_from_the_phone_starts_a_surface_once_the_hosts_user_is_gone_and_work_none() {
		for (says, then) in [(BLOCKED, &["alert", "alert"][..]), (WORKING, &["silent"])] {
			let (url, posts) = live_gateway(vec![409, 409, 202], &Arc::default());
			let (wakeup, mut daemon, _given, _phone) = live(&url);
			daemon.push.idle_from(idle);
			// The phone is gone, and its user sits at the host with a window
			// open.
			daemon.note(Note::Gone(2));
			let _window = welcomed(&mut daemon, 3);
			IDLE.set(Some(Duration::ZERO));
			let now = Instant::now();
			written(&mut daemon, 7, says);
			daemon.push_due(now);
			assert_eq!(heard_as(&next_post(&posts)), "silent");
			outcome(&mut daemon, &wakeup);

			// A minute without a touch: a wait is told, and a push starts a
			// surface for it. Work is only posted again.
			IDLE.set(Some(Duration::from_mins(1)));
			daemon.push_due(now + Duration::from_mins(1));
			for &expected in then {
				assert_eq!(heard_as(&next_post(&posts)), expected);
				outcome(&mut daemon, &wakeup);
			}
			nothing_more(&posts);
		}
	}

	#[test]
	fn a_change_of_what_the_agents_do_posts_the_live_surface_and_idle_minutes_end_it() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (wakeup, mut daemon, given, _phone) = live(&url);
		let now = Instant::now();

		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&body), ("update", false, "normal"));
		assert_eq!((body["stale_s"].as_u64(), body["dismiss_s"].as_u64()), (Some(180), Some(0)));
		let first = said(&given, &body["state"]);
		assert_eq!(
			(first["state"].as_str(), first["working"].as_u64(), first["waiting"].as_u64()),
			(Some("working"), Some(1), Some(0))
		);
		// The clear members repeat it for a view without the key.
		for member in ["state", "working", "waiting", "since", "at", "seq"] {
			assert_eq!(body["state"][member], first[member], "{member}");
		}
		let text = &first;
		assert_eq!((text["label"].as_str(), text["message"].as_str()), (Some("test"), Some("")));
		assert_eq!(text["host"].as_str(), Some(identity::hostname().as_str()));
		assert_eq!(text.get("ask"), None);
		outcome(&mut daemon, &wakeup);

		// Time alone posts nothing: the next post is the next change's,
		// numbered above the first and counting from the same moment.
		daemon.push_due(now + Duration::from_mins(1));
		written(&mut daemon, 7, b"working on it");
		daemon.push_due(now + Duration::from_mins(1));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now + Duration::from_mins(1));
		let (_, body) = next_post(&posts);
		assert_eq!(surface_post(&body), ("update", true, "high"), "a wait wakes the phone");
		let second = said(&given, &body["state"]);
		assert_eq!(second["state"].as_str(), Some("waiting"));
		assert_eq!(second["waiting"].as_u64(), Some(1));
		assert!(second["seq"].as_u64() > first["seq"].as_u64(), "{second} after {first}");
		assert_eq!(second["message"].as_str(), Some("Allow edit?"));
		outcome(&mut daemon, &wakeup);

		// A turn that fails alerts, without hurry.
		written(&mut daemon, 7, b"\x1b]7501;state=error\x07");
		daemon.push_due(now);
		assert_eq!(surface_post(&next_post(&posts).1), ("update", true, "normal"));
		outcome(&mut daemon, &wakeup);
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
		outcome(&mut daemon, &wakeup);

		// Its turn ends: told in silence, and three idle minutes later the
		// surface ends, its last state staying four more.
		written(&mut daemon, 7, DONE);
		daemon.push_due(now);
		let (_, body) = next_post(&posts);
		assert_eq!(surface_post(&body), ("update", false, "normal"));
		assert_eq!(said(&given, &body["state"])["state"].as_str(), Some("finished"));
		outcome(&mut daemon, &wakeup);
		assert_eq!(daemon.push_wait(now), Some(180_000));
		daemon.push_due(now + Duration::from_mins(3));
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&body), ("end", false, "high"));
		assert_eq!(body["dismiss_s"].as_u64(), Some(240));
		assert_eq!(said(&given, &body["state"])["state"].as_str(), Some("finished"));
		outcome(&mut daemon, &wakeup);
		assert_eq!(daemon.push_wait(now), None);
	}

	#[test]
	fn no_surface_at_the_gateway_is_posted_again_and_started_for_a_wait_with_the_phone_gone() {
		let (url, posts) = live_gateway(vec![409, 409, 409, 409, 202], &Arc::default());
		let (wakeup, mut daemon, given, _phone) = live(&url);
		written(&mut daemon, 7, WORKING);
		daemon.push_due(Instant::now());
		assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
		outcome(&mut daemon, &wakeup);

		// Its token is on the way: the state again five seconds later at
		// the latest, sooner once the phone says something, and no start.
		let wait = daemon
			.push_wait(Instant::now())
			.expect("a time to post again");
		assert!((4_000..=5_000).contains(&wait), "{wait}");
		daemon.note(Note::Request(2, Request::Presence { active: false }));
		let wait = daemon
			.push_wait(Instant::now())
			.expect("a time to post again");
		assert!(wait <= 1_000, "{wait}");
		daemon.push_due(Instant::now() + Duration::from_secs(1));
		assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
		outcome(&mut daemon, &wakeup);

		// The phone is gone: the state once more, and no start for work.
		daemon.note(Note::Gone(2));
		daemon.push_due(Instant::now() + Duration::from_secs(5));
		assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
		outcome(&mut daemon, &wakeup);

		// A push starts one for a wait, saying what the update said.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(Instant::now());
		let (_, update) = next_post(&posts);
		assert_eq!(surface_post(&update), ("update", true, "high"));
		outcome(&mut daemon, &wakeup);
		let (path, start) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&start), ("start", true, "high"));
		let (started, updated) = (said(&given, &start["state"]), said(&given, &update["state"]));
		assert_eq!(started["state"].as_str(), Some("waiting"));
		assert!(started["seq"].as_u64() > updated["seq"].as_u64());
		outcome(&mut daemon, &wakeup);
		assert_eq!(daemon.push_wait(Instant::now()), None);
	}

	#[test]
	fn a_wait_the_live_surface_tells_is_pushed_no_notification_unless_its_post_is_refused() {
		let (url, posts) = live_gateway(vec![202, 202, 409, 202], &Arc::default());
		let (wakeup, mut daemon, given, _phone) = live(&url);
		let now = Instant::now();

		// The surface takes the wait: one alert, and no notification.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&body), ("update", true, "high"));
		outcome(&mut daemon, &wakeup);
		// So there is none to take back when the wait ends: the next post
		// is the surface's again.
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&body), ("update", false, "normal"));
		outcome(&mut daemon, &wakeup);

		// The next wait's post finds no surface: the notification goes as
		// it would have without one.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(surface_post(&body), ("update", true, "high"));
		outcome(&mut daemon, &wakeup);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "notify");
		assert_eq!(
			(body["kind"].as_str(), body["priority"].as_str()),
			(Some("needs-you"), Some("high"))
		);
		let id = format!("{}.pane-7", given.grant);
		let sealed = body["sealed"].as_str().expect("a sealed text");
		let text = push::opened(&given.key, &given.grant, &id, Kind::NeedsYou, sealed)
			.expect("it opens under the phone's key");
		assert_eq!(text["seq"].as_u64(), Some(1), "the grant's first notification");
		assert_eq!(text["body"].as_str(), Some("Waiting for you: Allow edit?"));
		outcome(&mut daemon, &wakeup);
	}

	/// The gateway answers state number `seq` of the live surface of
	/// `given`, an `event`, with `end`. What the sender's own thread makes
	/// of the state is a note the test need not apply.
	fn answer(daemon: &mut Daemon, given: &PushGrant, event: Event, seq: u64, end: End) {
		let told = Told::Surface { event, seq };
		daemon.push_outcome(&Outcome { grant: given.grant.clone(), told, end });
	}

	/// The numbers of the last state posted to the live surface of `given`
	/// and of its last notification (0: none yet).
	fn numbers(daemon: &Daemon, given: &PushGrant) -> (u64, u64) {
		let grant = daemon.push.store.get(&given.grant).expect("the grant");
		(grant.shown_seq, grant.seq)
	}

	/// When a state posted now to the live surface of `given` ends for the
	/// calls it carries; `None` when it keeps its whole time.
	fn ends_by(daemon: &Daemon, given: &PushGrant) -> Option<Instant> {
		let grant = daemon.push.store.get(&given.grant).expect("the grant");
		Carried::end(&carried(&daemon.push.surfaces[&given.grant].owed, grant, &daemon.panes), 0)
	}

	/// The id of the next notification `posts` brings, whatever states come
	/// before it.
	fn next_notified(posts: &Receiver<(String, serde_json::Value)>) -> String {
		loop {
			let (path, body) = next_post(posts);
			if path == "notify" {
				return body["id"].as_str().expect("an id").to_owned();
			}
		}
	}

	#[test]
	fn a_call_left_to_a_surface_keeps_its_time_when_another_comes_after() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		fed_pane(&mut daemon, 8, "");
		daemon.note(Note::Gone(2));
		let began = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(began);
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		assert_eq!(ends_by(&daemon, &given), Some(began + ALERT_LIFE), "the start's time");
		// The start is on its way when the second pane waits too.
		written(&mut daemon, 8, BLOCKED);
		daemon.push_due(began + Duration::from_secs(10));
		assert_eq!(ends_by(&daemon, &given), Some(began + ALERT_LIFE), "the first wait's time");

		let (both, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, both, End::Expired);
		let told = [next_notified(&posts), next_notified(&posts)];
		assert_eq!(told, [7, 8].map(|pane| format!("{}.pane-{pane}", given.grant)));
		assert!(daemon.push.surfaces[&given.grant].owed.is_empty(), "each is told once");
	}

	#[test]
	fn a_start_asked_for_after_the_waits_time_is_one_notification_at_once() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (wakeup, mut daemon, given, _phone) = live(&url);
		daemon.note(Note::Gone(2));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(ago(Duration::from_secs(31)));
		// The loop hears of the refusal once the time is over.
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		assert!(numbers(&daemon, &given).0 > update, "a start is asked for");
		let (id, before) = notified(&mut daemon, &wakeup, &posts);
		assert_eq!(id, format!("{}.pane-7", given.grant));
		assert!(before.is_empty(), "no start is posted: {before:?}");
		assert_eq!(numbers(&daemon, &given).1, 1, "one notification");
		assert!(daemon.push.surfaces[&given.grant].owed.is_empty(), "and none after it");
	}

	#[test]
	fn a_wait_its_start_told_is_not_notified_with_a_later_one() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		fed_pane(&mut daemon, 8, "");
		daemon.note(Note::Gone(2));
		let now = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		let (start, _) = numbers(&daemon, &given);
		// The second pane waits before the loop hears that the start went.
		written(&mut daemon, 8, BLOCKED);
		daemon.push_due(now);
		answer(&mut daemon, &given, Event::Start, start, End::Sent);
		let (later, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, later, End::Expired);

		let id = next_notified(&posts);
		assert_eq!(id, format!("{}.pane-8", given.grant), "the start told the first wait");
		assert_eq!(numbers(&daemon, &given).1, 1, "one notification");
	}

	#[test]
	fn a_wait_answered_before_its_start_neither_shortens_it_nor_is_notified() {
		let (url, _posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		daemon.note(Note::Gone(2));
		let began = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(began);
		assert_eq!(ends_by(&daemon, &given), Some(began + ALERT_LIFE));
		written(&mut daemon, 7, WORKING);
		assert_eq!(ends_by(&daemon, &given), None);

		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		assert_eq!(numbers(&daemon, &given), (update, 0), "neither a start nor a notification");
		assert!(daemon.push.surfaces[&given.grant].owed.is_empty());
	}

	#[test]
	fn a_wait_answered_before_the_start_for_another_neither_shortens_it_nor_is_notified() {
		let (url, _posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		fed_pane(&mut daemon, 8, "");
		daemon.note(Note::Gone(2));
		let began = ago(Duration::from_secs(10));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(began);
		let second = Instant::now();
		written(&mut daemon, 8, BLOCKED);
		daemon.push_due(second);
		assert_eq!(ends_by(&daemon, &given), Some(began + ALERT_LIFE));
		written(&mut daemon, 7, WORKING);

		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		let (start, _) = numbers(&daemon, &given);
		assert!(start > update, "a start is asked for");
		assert_eq!(ends_by(&daemon, &given), Some(second + ALERT_LIFE), "the time of the one left");
		answer(&mut daemon, &given, Event::Start, start, End::Expired);
		assert_eq!(numbers(&daemon, &given).1, 1, "one notification, for the one left");
	}

	#[test]
	fn a_wait_no_notification_would_tell_keeps_its_starts_whole_time() {
		let (url, _posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, phone) = live(&url);
		let only = PushGrant { needs: false, ..given.clone() };
		daemon.note(Note::Request(2, Request::PushGrant { id: 2, grant: only }));
		assert_eq!(heard(&phone), [Reply::PushGrant { id: 2, error: None }]);
		daemon.note(Note::Gone(2));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(Instant::now());
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		assert!(numbers(&daemon, &given).0 > update, "a start is asked for");
		assert_eq!(daemon.push.surfaces[&given.grant].owed.len(), 1, "which carries the wait");
		assert_eq!(ends_by(&daemon, &given), None);
	}

	#[test]
	fn a_wait_its_start_told_in_time_is_no_notification() {
		let (url, _posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		daemon.note(Note::Gone(2));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(Instant::now());
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		let (start, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Start, start, End::Sent);
		assert_eq!(numbers(&daemon, &given).1, 0, "no notification");
		assert!(daemon.push.surfaces[&given.grant].owed.is_empty());
	}

	/// Takes the posts `daemon` made for `given` since it stood at the numbers
	/// `heard` and has it hear of their answers, and so on for those it makes
	/// then: how the phone hears of them.
	fn told_since(
		heard: &mut (u64, u64),
		daemon: &mut Daemon,
		given: &PushGrant,
		wakeup: &Wakeup,
		posts: &Receiver<(String, serde_json::Value)>,
	) -> Vec<String> {
		let mut told = Vec::new();
		loop {
			let made = numbers(daemon, given);
			let posted = u64::from(made.0 != heard.0) + (made.1 - heard.1);
			if posted == 0 {
				return told;
			}
			*heard = made;
			for _ in 0..posted {
				told.push(told_as(&next_post(posts)));
				outcome(daemon, wakeup);
			}
		}
	}

	/// When the loop of `daemon` looks after `now` though nothing changes.
	fn next_look(daemon: &Daemon, now: Instant) -> Option<Instant> {
		let left = u64::try_from(daemon.push_wait(now)?).expect("a time ahead");
		// It is cut to whole milliseconds.
		Some(now + Duration::from_millis(left + 1))
	}

	#[test]
	fn a_wait_whose_host_user_comes_back_before_the_gateway_answers_is_told_once_they_are_gone() {
		let mut wrong = Vec::new();
		for (needs, status, looks, expected) in [
			// It has no surface: one is started once they are gone.
			(true, 409, false, &["alert", "start"][..]),
			(true, 409, true, &["alert", "start"]),
			(false, 409, false, &["alert", "start"]),
			// It refuses the state: the next one tells the wait.
			(true, 413, false, &["alert"]),
			(false, 413, true, &["alert"]),
		] {
			let again = if status == 409 {
				vec![409; 3]
			} else {
				vec![status]
			};
			let (url, posts, go) = held_gateway(again);
			let given = PushGrant { needs, activity: true, ..grant(&url) };
			let (wakeup, mut daemon, given, _phone) = asking(given);
			daemon.push.idle_from(idle);
			daemon.note(Note::Gone(2));
			let _window = welcomed(&mut daemon, 3);
			IDLE.set(Some(Duration::from_mins(1)));
			let now = Instant::now();
			written(&mut daemon, 7, BLOCKED);
			daemon.push_due(now);
			assert_eq!(heard_as(&next_post(&posts)), "alert");
			let mut heard = numbers(&daemon, &given);
			IDLE.set(Some(Duration::ZERO));
			if looks {
				daemon.push_due(now + Duration::from_secs(2));
			}
			drop(go);
			outcome(&mut daemon, &wakeup);
			// While they are there only a state without the wait goes.
			let mut there = told_since(&mut heard, &mut daemon, &given, &wakeup, &posts);
			let later = next_look(&daemon, now).expect("a time to look again");
			daemon.push_due(later);
			there.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
			there.retain(|told| told != "silent");
			IDLE.set(Some(Duration::from_mins(1)));
			let mut gone = Vec::new();
			for after in [60, 70, 80] {
				daemon.push_due(later + Duration::from_secs(after));
				gone.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
			}
			gone.retain(|told| told != "silent");
			if !there.is_empty() || gone != expected {
				wrong.push((needs, status, looks, there, gone));
			}
		}
		assert_eq!(wrong, []);
	}

	#[test]
	fn a_wait_answered_at_the_host_before_the_gateway_answers_is_told_no_more() {
		let (url, posts, go) = held_gateway(vec![409; 3]);
		let (wakeup, mut daemon, given, _phone) = live(&url);
		daemon.push.idle_from(idle);
		daemon.note(Note::Gone(2));
		let _window = welcomed(&mut daemon, 3);
		IDLE.set(Some(Duration::from_mins(1)));
		let now = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(heard_as(&next_post(&posts)), "alert");
		let mut heard = numbers(&daemon, &given);
		IDLE.set(Some(Duration::ZERO));
		drop(go);
		outcome(&mut daemon, &wakeup);
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now + Duration::from_secs(2));
		let mut told = told_since(&mut heard, &mut daemon, &given, &wakeup, &posts);
		IDLE.set(Some(Duration::from_mins(1)));
		daemon.push_due(now + Duration::from_mins(2));
		told.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
		told.retain(|told| told != "silent");
		assert_eq!(told, Vec::<String>::new());
	}

	#[test]
	fn a_held_back_wait_a_start_tells_is_told_by_no_later_look() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		daemon.push.idle_from(idle);
		daemon.note(Note::Gone(2));
		let _window = welcomed(&mut daemon, 3);
		IDLE.set(Some(Duration::from_mins(1)));
		let now = Instant::now();
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(told_as(&next_post(&posts)), "alert");
		IDLE.set(Some(Duration::ZERO));
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		// The next state goes without the wait.
		fed_pane(&mut daemon, 8, "");
		written(&mut daemon, 8, WORKING);
		daemon.push_due(Instant::now());
		assert_eq!(told_as(&next_post(&posts)), "silent");
		// Their minute is over when the gateway answers it, which the loop
		// hears before it looks.
		IDLE.set(Some(Duration::from_mins(1)));
		daemon.push.desk = None;
		let (update, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		assert_eq!(told_as(&next_post(&posts)), "start");
		// Before the loop hears of the start, and after.
		let (start, _) = numbers(&daemon, &given);
		daemon.push_due(now + Duration::from_secs(70));
		assert_eq!(numbers(&daemon, &given), (start, 0));
		answer(&mut daemon, &given, Event::Start, start, End::Sent);
		daemon.push_due(now + Duration::from_secs(80));
		assert_eq!(numbers(&daemon, &given), (start, 0));
	}

	#[test]
	fn a_held_wait_released_after_its_first_time_is_over_has_its_whole_time_again() {
		let (url, _posts) = live_gateway(Vec::new(), &Arc::default());
		let (_wakeup, mut daemon, given, _phone) = live(&url);
		daemon.push.idle_from(idle);
		daemon.note(Note::Gone(2));
		let _window = welcomed(&mut daemon, 3);
		IDLE.set(Some(Duration::from_mins(1)));
		let began = ago(Duration::from_secs(27));
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(began);
		assert_eq!(ends_by(&daemon, &given), Some(began + ALERT_LIFE));
		// The host's user is back before the gateway answers.
		IDLE.set(Some(Duration::ZERO));
		let (first, _) = numbers(&daemon, &given);
		answer(&mut daemon, &given, Event::Update, first, End::Missing);
		assert_eq!(numbers(&daemon, &given), (first, 0), "held back while they are there");
		assert_eq!(ends_by(&daemon, &given), None);

		IDLE.set(Some(Duration::from_mins(1)));
		let gone = Instant::now() + Duration::from_mins(1);
		daemon.push_due(gone);
		let (update, _) = numbers(&daemon, &given);
		assert!(update > first, "it is told once they are gone");
		assert_eq!(ends_by(&daemon, &given), Some(gone + ALERT_LIFE));
		answer(&mut daemon, &given, Event::Update, update, End::Missing);
		let (start, notified) = numbers(&daemon, &given);
		assert!(start > update && notified == 0, "a start is asked for");
		assert_eq!(ends_by(&daemon, &given), Some(gone + ALERT_LIFE), "in the same time");
	}

	#[test]
	fn a_wait_no_notification_tells_starts_a_surface_once_its_phone_is_gone() {
		/// When the phone goes.
		#[derive(Clone, Copy, Debug, PartialEq)]
		enum Goes {
			/// Before the gateway answers the wait's state.
			First,
			/// Before the state is posted again.
			Answered,
			/// Once the state was posted again as often as it is.
			Tried,
		}
		let mut wrong = Vec::new();
		for (needs, goes, statuses, expected) in [
			(false, Goes::First, vec![409], &["start"][..]),
			(false, Goes::Answered, vec![409; 2], &["alert", "start"]),
			(false, Goes::Tried, vec![409; 6], &["alert", "start"]),
			// One the gateway took meanwhile, or a notification told, is told.
			(false, Goes::Tried, vec![409, 202], &[]),
			(true, Goes::Answered, vec![409, 202, 409], &[]),
		] {
			let case = format!("{needs}, {goes:?}, {statuses:?}");
			let (url, posts, go) = held_gateway(statuses);
			let given = PushGrant { needs, activity: true, ..grant(&url) };
			let (wakeup, mut daemon, given, _phone) = asking(given);
			let mut now = Instant::now();
			written(&mut daemon, 7, BLOCKED);
			daemon.push_due(now);
			assert_eq!(heard_as(&next_post(&posts)), "alert");
			let mut heard = numbers(&daemon, &given);
			if goes == Goes::First {
				daemon.note(Note::Gone(2));
			}
			drop(go);
			outcome(&mut daemon, &wakeup);
			let mut there = Vec::new();
			if goes != Goes::First {
				there.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
			}
			if goes == Goes::Tried {
				for _ in 0..4 {
					let Some(next) = next_look(&daemon, now) else {
						break;
					};
					now = next;
					daemon.push_due(now);
					there.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
				}
			}
			daemon.note(Note::Gone(2));
			let mut gone = Vec::new();
			for _ in 0..3 {
				daemon.push_due(now);
				gone.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
				let Some(next) = next_look(&daemon, now) else {
					break;
				};
				now = next;
			}
			gone.retain(|told| told != "silent");
			if gone != expected || there.contains(&String::from("start")) {
				wrong.push((case, there, gone));
			}
		}
		assert_eq!(wrong, []);
	}

	#[test]
	fn a_wait_no_notification_tells_is_told_though_its_surface_took_no_state_before() {
		let (url, posts) = live_gateway(vec![409; 7], &Arc::default());
		let given = PushGrant { needs: false, activity: true, ..grant(&url) };
		let (wakeup, mut daemon, given, _phone) = asking(given);
		let mut heard = numbers(&daemon, &given);
		let mut now = Instant::now();
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		let mut told = told_since(&mut heard, &mut daemon, &given, &wakeup, &posts);
		while let Some(next) = next_look(&daemon, now) {
			now = next;
			daemon.push_due(now);
			told.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
		}
		assert_eq!(told, ["silent"; 5]);
		// The host gave up on its token, and an agent waits.
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let mut told = told_since(&mut heard, &mut daemon, &given, &wakeup, &posts);
		daemon.note(Note::Gone(2));
		daemon.push_due(now);
		told.extend(told_since(&mut heard, &mut daemon, &given, &wakeup, &posts));
		assert_eq!(told, ["alert", "alert", "start"]);
	}

	/// The host ends the surface of `given`, whose phone is gone, and the
	/// gateway takes that: the phone is known to run none.
	fn surface_over(
		daemon: &mut Daemon,
		given: &PushGrant,
		posts: &Receiver<(String, serde_json::Value)>,
	) {
		daemon.note(Note::Gone(2));
		for (says, event) in [(WORKING, Event::Update), (CLEAR, Event::End)] {
			written(daemon, 7, says);
			daemon.push_due(Instant::now());
			assert_eq!(next_post(posts).1["event"].as_str(), Some(event.as_str()));
			let (state, _) = numbers(daemon, given);
			answer(daemon, given, event, state, End::Sent);
		}
	}

	#[test]
	fn a_wait_no_notification_tells_is_tried_again_until_the_gateway_takes_it() {
		/// What came before the wait.
		#[derive(Clone, Copy, Debug)]
		enum Before {
			/// Nothing: the phone may run a surface.
			Nothing,
			/// The host ended the phone's surface.
			Ended,
			/// A push started one for another wait.
			Started,
		}
		let missing = End::Missing;
		let late = End::Expired;
		for (before, ends, expected) in [
			// The gateway is out of reach for each start.
			(Before::Ended, vec![late, late, End::Sent], vec!["start"; 3]),
			// And for all the tries of the state, and one after them. Back, it
			// has no surface.
			(
				Before::Nothing,
				[vec![late; 6], vec![missing, End::Sent]].concat(),
				[vec!["alert"; 7], vec!["start"]].concat(),
			),
			// The token of the surface a push started comes after them.
			(Before::Started, [vec![missing; 6], vec![End::Sent]].concat(), vec!["alert"; 7]),
		] {
			let (url, posts) = live_gateway(Vec::new(), &Arc::default());
			let given = PushGrant { needs: false, activity: true, ..grant(&url) };
			let (_wakeup, mut daemon, given, _phone) = asking(given);
			daemon.note(Note::Gone(2));
			fed_pane(&mut daemon, 8, "");
			if !matches!(before, Before::Nothing) {
				surface_over(&mut daemon, &given, &posts);
			}
			let mut now = Instant::now();
			if matches!(before, Before::Started) {
				written(&mut daemon, 8, BLOCKED);
				daemon.push_due(now);
				assert_eq!(told_as(&next_post(&posts)), "start");
				let (start, _) = numbers(&daemon, &given);
				answer(&mut daemon, &given, Event::Start, start, End::Sent);
			}
			let (mut state, _) = numbers(&daemon, &given);
			written(&mut daemon, 7, BLOCKED);
			daemon.push_due(now);
			let mut told = Vec::new();
			for end in ends {
				if numbers(&daemon, &given).0 == state {
					now = next_look(&daemon, now)
						.unwrap_or_else(|| panic!("{before:?}: given up after {told:?}"));
					daemon.push_due(now);
				}
				let (made, _) = numbers(&daemon, &given);
				assert!(made > state, "{before:?}: nothing posted after {told:?}");
				state = made;
				let post = next_post(&posts);
				told.push(told_as(&post));
				let event = if post.1["event"] == "start" {
					Event::Start
				} else {
					Event::Update
				};
				answer(&mut daemon, &given, event, state, end);
			}
			assert_eq!(told, expected, "{before:?}");
			// The gateway took it: that is all.
			assert_eq!(daemon.push_wait(now), None, "{before:?}");
			assert_eq!(numbers(&daemon, &given), (state, 0), "{before:?}");
		}
	}

	#[test]
	fn a_wait_to_try_again_goes_neither_while_the_hosts_user_is_there_nor_once_it_is_over() {
		for over in [false, true] {
			let (url, posts) = live_gateway(Vec::new(), &Arc::default());
			let given = PushGrant { needs: false, activity: true, ..grant(&url) };
			let (_wakeup, mut daemon, given, _phone) = asking(given);
			daemon.push.idle_from(idle);
			let _window = welcomed(&mut daemon, 3);
			IDLE.set(Some(Duration::from_mins(1)));
			surface_over(&mut daemon, &given, &posts);
			let now = Instant::now();
			written(&mut daemon, 7, BLOCKED);
			daemon.push_due(now);
			assert_eq!(told_as(&next_post(&posts)), "start");
			let (start, _) = numbers(&daemon, &given);
			answer(&mut daemon, &given, Event::Start, start, End::Expired);

			// They are back when its time to be tried again comes.
			IDLE.set(Some(Duration::ZERO));
			let again = next_look(&daemon, now).expect("a time to try again");
			daemon.push_due(again);
			assert_eq!(numbers(&daemon, &given), (start, 0), "held back");
			if over {
				written(&mut daemon, 7, WORKING);
			}
			IDLE.set(Some(Duration::from_mins(1)));
			let gone = next_look(&daemon, again).expect("a time to look for them");
			daemon.push_due(gone);
			let expected = if over { "silent" } else { "start" };
			assert_eq!(told_as(&next_post(&posts)), expected);
			assert_eq!((numbers(&daemon, &given).1, next_look(&daemon, gone)), (0, None));
		}
	}

	#[test]
	fn only_the_client_that_gave_a_grant_lifts_the_stop_of_its_live_surface() {
		let (url, posts) = live_gateway(vec![410], &Arc::default());
		let (wakeup, mut daemon, given, alice) = live(&url);
		let other = phone(&mut daemon, 3, "mallory@github");
		daemon.note(Note::Request(3, Request::Presence { active: false }));
		let now = Instant::now();

		// The push service knows the surface no more: nothing is posted
		// to it from here on.
		written(&mut daemon, 7, WORKING);
		daemon.push_due(now);
		assert_eq!(next_post(&posts).0, "activity");
		outcome(&mut daemon, &wakeup);

		// Another phone hands the same grant over: refused, and the stop
		// stays, so the next wait is a notification's to tell.
		daemon.note(Note::Request(3, Request::PushGrant { id: 8, grant: given.clone() }));
		let refused = heard(&other)
			.iter()
			.any(|reply| matches!(reply, Reply::PushGrant { id: 8, error: Some(_) }));
		assert!(refused);
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		assert_eq!(next_post(&posts).0, "notify");
		outcome(&mut daemon, &wakeup);

		// The phone that gave it hands it over again: its surface is told
		// how the panes stand at once.
		daemon.note(Note::Request(2, Request::PushGrant { id: 9, grant: given.clone() }));
		assert!(heard(&alice).contains(&Reply::PushGrant { id: 9, error: None }));
		daemon.push_due(now);
		let (path, body) = next_post(&posts);
		assert_eq!(path, "activity");
		assert_eq!(body["event"].as_str(), Some("update"));
		assert_eq!(said(&given, &body["state"])["state"].as_str(), Some("waiting"));
	}

	#[test]
	fn a_grant_that_goes_takes_its_surface_and_the_questions_it_was_shown_along() {
		let (url, posts) = live_gateway(Vec::new(), &Arc::default());
		let (wakeup, mut daemon, given, _phone) = live(&url);
		let typed = surfaced(&mut daemon, 7);
		let now = Instant::now();
		written(&mut daemon, 7, ASKS.as_bytes());
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (_, body) = next_post(&posts);
		let ask = said(&given, &body["state"])["ask"].clone();
		let first = ask["id"].as_str().expect("an ask").to_owned();
		outcome(&mut daemon, &wakeup);

		// Its phone takes the grant back: nothing of it is left, and an
		// answer the poll under way still brings reaches nobody.
		daemon.note(Note::Request(2, Request::PushRevoke { grant: given.grant.clone() }));
		assert!(daemon.push.store.grants().is_empty() && daemon.push.surfaces.is_empty());
		assert_eq!(daemon.push.asks.of(&first, unix_now()), None);
		let reply = |ask: &str| {
			let reply = activity::Reply {
				ask:    ask.to_owned(),
				answer: String::from("deny"),
				at:     unix_now(),
			};
			let sealed = activity::seal_reply(&reply, &given.key, &given.grant).expect("sealed");
			Polled { grant: given.grant.clone(), heard: Heard::Answers(vec![sealed]) }
		};
		daemon.note(Note::Answers(reply(&first)));
		assert_eq!(actions(&typed), Vec::<serde_json::Value>::new());

		// Given again, the same question is asked under another id, and
		// the earlier one answers nothing.
		daemon.note(Note::Request(2, Request::PushGrant { id: 2, grant: given.clone() }));
		daemon.push_due(now);
		let (_, body) = next_post(&posts);
		let ask = said(&given, &body["state"])["ask"].clone();
		let second = ask["id"].as_str().expect("an ask").to_owned();
		assert_ne!(second, first);
		daemon.note(Note::Answers(reply(&first)));
		assert_eq!(actions(&typed), Vec::<serde_json::Value>::new());
		daemon.note(Note::Answers(reply(&second)));
		assert_eq!(actions(&typed), [
			serde_json::json!({ "ev": "action", "sf": "s1", "id": "n1", "act": "deny" })
		]);
	}

	/// Pane 7 asks `Allow edit?`, its surface's post still to be confirmed,
	/// and the phone denies it: the daemon as the answer left it.
	fn denied(url: &str, posts: &Receiver<(String, serde_json::Value)>) -> (Wakeup, Daemon) {
		let (wakeup, mut daemon, given, _phone) = live(url);
		let typed = surfaced(&mut daemon, 7);
		written(&mut daemon, 7, ASKS.as_bytes());
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(Instant::now());
		let (_, body) = next_post(posts);
		assert_eq!(surface_post(&body), ("update", true, "high"));
		let ask = said(&given, &body["state"])["ask"]["id"].clone();
		let reply = activity::Reply {
			ask:    ask.as_str().expect("an ask").to_owned(),
			answer: String::from("deny"),
			at:     unix_now(),
		};
		let sealed = activity::seal_reply(&reply, &given.key, &given.grant).expect("sealed");
		daemon.push_answers(&Polled { grant: given.grant, heard: Heard::Answers(vec![sealed]) });
		assert_eq!(actions(&typed).len(), 1, "its program got the answer");
		assert_eq!(daemon.panes[&7].attention.state(), AttentionState::Waiting, "and said nothing");
		(wakeup, daemon)
	}

	#[test]
	fn an_ask_answered_before_its_post_is_confirmed_alerts_no_more_and_the_next_one_does() {
		// A new status report asks next, or its surface alone does.
		let status = b"\x1b]7501;state=blocked:msg=QWxsb3cgcHVzaD8=\x07".to_vec();
		let surface = concat!(
			"\x1b_tsp;f;{\"sf\":\"s1\",\"s\":2,",
			"\"ops\":[[\"set\",\"n1\",{\"status\":null}],[\"add\",\"n2\",\"main\",null,",
			"{\"id\":\"n2\",\"k\":\"text\",\"p\":{\"text\":\"Allow \
			 push?\",\"status\":\"ask\"}}]]}\x1b\\",
		)
		.as_bytes()
		.to_vec();
		for next in [status, surface] {
			// The gateway did not take the first: nothing says it was told.
			let (url, posts) = live_gateway(vec![500], &Arc::default());
			let (wakeup, mut daemon) = denied(&url, &posts);
			daemon.push_due(Instant::now());
			assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
			outcome(&mut daemon, &wakeup);
			written(&mut daemon, 7, &next);
			daemon.push_due(Instant::now());
			assert_eq!(surface_post(&next_post(&posts).1), ("update", true, "high"));
		}
	}

	#[test]
	fn an_answered_ask_starts_no_surface_while_its_pane_still_says_it_waits() {
		let (url, posts) = live_gateway(vec![409], &Arc::default());
		let (wakeup, mut daemon) = denied(&url, &posts);
		daemon.note(Note::Gone(2));
		outcome(&mut daemon, &wakeup);
		// A start or a notification would come before the state without its
		// buttons.
		daemon.push_due(Instant::now());
		assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
	}

	#[test]
	fn an_answered_ask_the_gateway_never_took_is_pushed_no_notification() {
		let (url, posts) = live_gateway(vec![413, 413], &Arc::default());
		let (wakeup, mut daemon) = denied(&url, &posts);
		outcome(&mut daemon, &wakeup);
		// Its buttons go, which is refused too; then its program goes on. A
		// notification would come before that.
		daemon.push_due(Instant::now());
		assert_eq!(heard_as(&next_post(&posts)), "silent");
		outcome(&mut daemon, &wakeup);
		written(&mut daemon, 7, WORKING);
		daemon.push_due(Instant::now());
		assert_eq!(heard_as(&next_post(&posts)), "silent");
	}

	#[test]
	fn an_answer_reaches_the_pane_only_for_the_question_it_asks_now_from_its_grants_phone() {
		let answers = Arc::<Mutex<Vec<String>>>::default();
		let (url, posts) = live_gateway(Vec::new(), &answers);
		let (wakeup, mut daemon, given, _phone) = live(&url);
		let typed = surfaced(&mut daemon, 7);
		let now = Instant::now();
		let reply = |ask: &str, answer: &str, key: &[u8; 32]| {
			let reply = activity::Reply {
				ask:    ask.to_owned(),
				answer: answer.to_owned(),
				at:     unix_now(),
			};
			activity::seal_reply(&reply, key, &given.grant).expect("sealed")
		};

		// The pane asks: its surface shows the question under a fresh id,
		// good for ten minutes.
		written(&mut daemon, 7, ASKS.as_bytes());
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (_, body) = next_post(&posts);
		let ask = said(&given, &body["state"])["ask"].clone();
		let first = ask["id"].as_str().expect("an ask").to_owned();
		assert_eq!(URL_SAFE_NO_PAD.decode(&first).ok().map(|id| id.len()), Some(16));
		assert_eq!(ask["scopes"].as_bool(), Some(false));
		let left = ask["expires"].as_u64().expect("its end") - unix_now();
		assert!((590..=600).contains(&left), "{left}");
		outcome(&mut daemon, &wakeup);

		// Sealed under another key, naming no question, saying nothing
		// known: all dropped.
		*answers.lock() = vec![
			reply(&first, "deny", &[9; 32]),
			reply("AAAAAAAAAAAAAAAAAAAAAA", "deny", &given.key),
			reply(&first, "open", &given.key),
		];
		answered(&mut daemon, &wakeup);
		assert_eq!(actions(&typed), Vec::<serde_json::Value>::new());

		// The answer to its question goes to its program as the
		// approval's own button would send it, once.
		*answers.lock() =
			vec![reply(&first, "deny", &given.key), reply(&first, "allow-once", &given.key)];
		answered(&mut daemon, &wakeup);
		assert_eq!(actions(&typed), [
			serde_json::json!({ "ev": "action", "sf": "s1", "id": "n1", "act": "deny" })
		]);

		// The pane goes on and asks again: another question, another id,
		// and the earlier one answers nothing.
		written(&mut daemon, 7, WORKING);
		written(&mut daemon, 7, BLOCKED);
		daemon.push_due(now);
		let (_, body) = next_post(&posts);
		let ask = said(&given, &body["state"])["ask"].clone();
		let second = ask["id"].as_str().expect("an ask").to_owned();
		assert_ne!(second, first);
		outcome(&mut daemon, &wakeup);
		*answers.lock() = vec![reply(&first, "allow-once", &given.key)];
		answered(&mut daemon, &wakeup);
		assert_eq!(actions(&typed), Vec::<serde_json::Value>::new());
		*answers.lock() = vec![reply(&second, "allow-session", &given.key)];
		answered(&mut daemon, &wakeup);
		assert_eq!(actions(&typed), [
			serde_json::json!({ "ev": "action", "sf": "s1", "id": "n1", "act": "allow" })
		]);
	}
}
