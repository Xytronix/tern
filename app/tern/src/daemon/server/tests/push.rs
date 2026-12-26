//! A phone's live surface as its push gateway sees it, with the gateway and
//! the phone that `server/push.rs`'s own tests use too.

use std::{
	io::{BufRead as _, BufReader, Read as _, Write as _},
	net::{TcpListener, TcpStream},
	path::Path,
	sync::Arc,
	time::{Duration, Instant},
};

use flume::Receiver;
use parking_lot::Mutex;
use stencil_encoding::base64::{Engine as _, URL_SAFE_NO_PAD};

use super::{
	super::{ClientKind, Daemon, Note, Reply, Request, Wakeup, channel},
	Frames, fed_pane, heard, join, written,
};
use crate::daemon::{
	identity::{Hop, Identity, Method},
	state,
	wire::{self, PushGrant},
};

/// How long another thread gets to do its part.
pub(in crate::daemon::server) const WAIT: Duration = Duration::from_secs(10);

/// A pane's program says it waits, asking `Allow edit?`.
pub(in crate::daemon::server) const BLOCKED: &[u8] =
	b"\x1b]7501;state=blocked:msg=QWxsb3cgZWRpdD8=\x07";

/// A pane's program says it works.
pub(in crate::daemon::server) const WORKING: &[u8] = b"\x1b]7501;state=working\x07";

/// A daemon without panes, clients or a file for its grants, and the
/// loop's end of its notes.
pub(in crate::daemon::server) fn daemon() -> (Wakeup, Daemon) {
	let (wakeup, notes) = channel().expect("channel");
	(wakeup, Daemon::new(Path::new("daemon.sock"), state::Store::new(None), notes))
}

/// A phone: connection `conn` of `daemon` through the network service,
/// which verified it as `who`, welcomed; its frames arrive on the
/// receiver.
pub(in crate::daemon::server) fn phone(daemon: &mut Daemon, conn: u64, who: &str) -> Frames {
	let rx = join(daemon, conn);
	let hop = Hop::new(who, Method::Tailscale, "phone", "desk", "alice");
	daemon.note(Note::Request(conn, Request::Hello {
		version:  wire::VERSION,
		identity: Some(Identity { hops: vec![hop] }),
		kind:     ClientKind::Window,
		window:   String::new(),
		fresh:    false,
		every:    false,
	}));
	heard(&rx);
	rx
}

/// A well-formed grant at `gateway`.
pub(in crate::daemon::server) fn grant(gateway: &str) -> PushGrant {
	PushGrant {
		gateway:  gateway.to_owned(),
		grant:    URL_SAFE_NO_PAD.encode([1; 16]),
		secret:   URL_SAFE_NO_PAD.encode([2; 32]),
		key:      [3; 32],
		device:   String::from("Zoë’s iPhone"),
		needs:    true,
		turns:    true,
		activity: false,
	}
}

/// What `reader`'s client asks: the request line, the `Authorization`
/// header and the body.
pub(in crate::daemon::server) fn request_of(
	reader: &mut BufReader<TcpStream>,
) -> (String, String, String) {
	let (mut request, mut authorization, mut length) = (String::new(), String::new(), 0);
	let mut line = String::new();
	while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
		let lower = line.to_ascii_lowercase();
		if request.is_empty() {
			request = line.trim().to_owned();
		} else if let Some(value) = lower.strip_prefix("content-length:") {
			length = value.trim().parse().unwrap_or(0);
		} else if lower.starts_with("authorization:") {
			authorization = line["authorization:".len()..].trim().to_owned();
		}
		line.clear();
	}
	let mut body = vec![0; length];
	let _ = reader.read_exact(&mut body);
	(request, authorization, String::from_utf8_lossy(&body).into_owned())
}

/// Answers `reader`'s client `status` with `body` and closes; a `429` has
/// room again in twenty seconds.
pub(in crate::daemon::server) fn respond(
	reader: &mut BufReader<TcpStream>,
	status: u16,
	body: &str,
) {
	let retry = if status == 429 {
		"Retry-After: 20\r\n"
	} else {
		""
	};
	let answer = format!(
		"HTTP/1.1 {status} Answer\r\n{retry}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
		body.len()
	);
	let _ = reader.get_mut().write_all(answer.as_bytes());
}

/// A gateway on this machine that also hands out answers: each post is
/// answered with the next of `statuses` (`202` once they ran out) and
/// arrives on the receiver as its path's last part (`activity`,
/// `notify`) and its body; each poll takes what `answers` holds.
pub(in crate::daemon::server) fn live_gateway(
	statuses: Vec<u16>,
	answers: &Arc<Mutex<Vec<String>>>,
) -> (String, Receiver<(String, serde_json::Value)>) {
	let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
	let url = format!("http://{}", listener.local_addr().expect("its address"));
	let (tx, rx) = flume::unbounded();
	let answers = Arc::clone(answers);
	stencil_thread::Builder::new("test-push-gateway", stencil_thread::Qos::User)
		.spawn(move || {
			let mut statuses = statuses.into_iter();
			loop {
				let Ok((stream, _)) = listener.accept() else {
					return;
				};
				let mut reader = BufReader::new(stream);
				let (request, _, body) = request_of(&mut reader);
				let path = request.split(' ').nth(1).unwrap_or_default();
				if request.starts_with("GET ") {
					let queued = std::mem::take(&mut *answers.lock());
					if queued.is_empty() {
						// The real one holds an empty poll open.
						std::thread::sleep(Duration::from_millis(20));
					}
					let queued: Vec<_> = queued
						.iter()
						.map(|sealed| serde_json::json!({ "sealed": sealed }))
						.collect();
					let body = serde_json::json!({ "answers": queued }).to_string();
					respond(&mut reader, 200, &body);
					continue;
				}
				respond(&mut reader, statuses.next().unwrap_or(202), "{}");
				let last = path.rsplit('/').next().unwrap_or_default().to_owned();
				let body = serde_json::from_str(&body).unwrap_or_default();
				if tx.send((last, body)).is_err() {
					return;
				}
			}
		})
		.expect("the gateway's thread");
	(url, rx)
}

/// Applies the notes other threads send `daemon`, up to and with the
/// push sender's next.
pub(in crate::daemon::server) fn outcome(daemon: &mut Daemon, wakeup: &Wakeup) {
	loop {
		let note = wakeup.rx.recv_timeout(WAIT).expect("the sender's note");
		let pushed = matches!(note, Note::Push(_));
		daemon.note(note);
		if pushed {
			return;
		}
	}
}

/// A daemon with pane 7 whose phone (connection 2, kept by its
/// receiver, its app away) handed it a grant at `url` that asks for its
/// live surface.
pub(in crate::daemon::server) fn live(url: &str) -> (Wakeup, Daemon, PushGrant, Frames) {
	let (wakeup, mut daemon) = daemon();
	let phone = phone(&mut daemon, 2, "alice@github");
	let given = PushGrant { activity: true, ..grant(url) };
	daemon.note(Note::Request(2, Request::PushGrant { id: 1, grant: given.clone() }));
	assert_eq!(heard(&phone), [Reply::PushGrant { id: 1, error: None }]);
	daemon.note(Note::Request(2, Request::Presence { active: false }));
	fed_pane(&mut daemon, 7, "");
	(wakeup, daemon, given, phone)
}

/// The next post `posts` brings: where it went and what it said.
pub(in crate::daemon::server) fn next_post(
	posts: &Receiver<(String, serde_json::Value)>,
) -> (String, serde_json::Value) {
	posts.recv_timeout(WAIT).expect("a post")
}

/// The event, alert and priority of the live surface's post `body`.
pub(in crate::daemon::server) fn surface_post(body: &serde_json::Value) -> (&str, bool, &str) {
	(
		body["event"].as_str().expect("an event"),
		body["alert"].as_bool().expect("an alert"),
		body["priority"].as_str().expect("a priority"),
	)
}

/// The time `before` now.
pub(in crate::daemon::server) fn ago(before: Duration) -> Instant {
	Instant::now()
		.checked_sub(before)
		.expect("a time before now")
}

/// Applies the notes other threads send `daemon` until `posts` brings a
/// notification: its id, and what was posted before it.
pub(in crate::daemon::server) fn notified(
	daemon: &mut Daemon,
	wakeup: &Wakeup,
	posts: &Receiver<(String, serde_json::Value)>,
) -> (String, Vec<serde_json::Value>) {
	let until = Instant::now() + 4 * WAIT;
	let mut before = Vec::new();
	while Instant::now() < until {
		if let Ok(note) = wakeup.rx.recv_timeout(Duration::from_millis(20)) {
			daemon.note(note);
		}
		for (path, body) in posts.try_iter() {
			if path == "notify" {
				return (body["id"].as_str().expect("an id").to_owned(), before);
			}
			before.push(body);
		}
	}
	panic!("no notification after {before:?}");
}

#[test]
fn a_wait_whose_start_fails_too_is_notified_thirty_seconds_after_it_began() {
	// The update finds no surface, and the gateway fails from then on.
	let statuses = std::iter::once(409).chain([503; 20]).collect();
	let (url, posts) = live_gateway(statuses, &Arc::default());
	let (wakeup, mut daemon, given, _phone) = live(&url);
	daemon.note(Note::Gone(2));
	// Four of the thirty seconds are left.
	let began = ago(Duration::from_secs(26));
	written(&mut daemon, 7, BLOCKED);
	daemon.push_due(began);

	let (id, before) = notified(&mut daemon, &wakeup, &posts);
	let took = began.elapsed();
	assert_eq!(id, format!("{}.pane-7", given.grant));
	assert_eq!(surface_post(&before[0]), ("update", true, "high"));
	assert_eq!(surface_post(&before[1]), ("start", true, "high"));
	assert!(took < Duration::from_secs(32), "{took:?} after the wait began");
}

#[test]
fn a_start_the_gateway_puts_off_past_the_waits_time_is_a_notification() {
	// It asks for a longer wait than the four seconds left.
	let (url, posts) = live_gateway(vec![409, 429], &Arc::default());
	let (wakeup, mut daemon, _, _phone) = live(&url);
	daemon.note(Note::Gone(2));
	let began = ago(Duration::from_secs(26));
	written(&mut daemon, 7, BLOCKED);
	daemon.push_due(began);
	let (_, before) = notified(&mut daemon, &wakeup, &posts);
	let took = began.elapsed();
	assert_eq!(before.len(), 2, "the update and one try of the start: {before:?}");
	assert!(took < Duration::from_secs(32), "{took:?} after the wait began");
}

#[test]
fn a_wait_the_spent_budget_holds_back_is_a_notification_when_its_time_is_over() {
	let (url, posts) = live_gateway(Vec::new(), &Arc::default());
	let (wakeup, mut daemon, _, _phone) = live(&url);
	daemon.note(Note::Gone(2));
	for turn in 0..20 {
		written(&mut daemon, 7, if turn % 2 == 0 { BLOCKED } else { WORKING });
		daemon.push_due(Instant::now());
		outcome(&mut daemon, &wakeup);
	}
	// The budget has room again in half a minute, the wait less than a
	// second left.
	let began = ago(Duration::from_millis(29_700));
	written(&mut daemon, 7, BLOCKED);
	daemon.push_due(began);
	let (_, before) = notified(&mut daemon, &wakeup, &posts);
	let took = began.elapsed();
	assert_eq!(before.len(), 20, "its state never had its turn");
	assert!(took < Duration::from_secs(32), "{took:?} after the wait began");
}
