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

/// A pane's program says it finished its turn.
pub(in crate::daemon::server) const DONE: &[u8] = b"\x1b]7501;state=done\x07";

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
/// room again in a minute.
pub(in crate::daemon::server) fn respond(
	reader: &mut BufReader<TcpStream>,
	status: u16,
	body: &str,
) {
	let retry = if status == 429 {
		"Retry-After: 60\r\n"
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

#[test]
fn a_wait_answered_before_its_post_is_confirmed_leaves_the_next_state_silent() {
	let (url, posts) = live_gateway(vec![202, 202], &Arc::default());
	let (wakeup, mut daemon, _given, _phone) = live(&url);
	let now = Instant::now();
	written(&mut daemon, 7, BLOCKED);
	daemon.push_due(now);
	assert_eq!(surface_post(&next_post(&posts).1), ("update", true, "high"));
	written(&mut daemon, 7, WORKING);
	daemon.push_due(now);
	assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
	outcome(&mut daemon, &wakeup);
	outcome(&mut daemon, &wakeup);
}

#[test]
fn a_finished_turn_its_surface_cannot_show_within_half_a_minute_is_pushed_at_once() {
	let (url, posts) = live_gateway(vec![202, 429, 202], &Arc::default());
	let (wakeup, mut daemon, _given, _phone) = live(&url);
	let now = Instant::now();
	written(&mut daemon, 7, WORKING);
	daemon.push_due(now);
	assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
	outcome(&mut daemon, &wakeup);

	// Told in silence, but the gateway has no room for it for a minute.
	written(&mut daemon, 7, DONE);
	daemon.push_due(now);
	assert_eq!(surface_post(&next_post(&posts).1), ("update", false, "normal"));
	outcome(&mut daemon, &wakeup);
	let (path, body) = next_post(&posts);
	assert_eq!((path.as_str(), body["kind"].as_str()), ("notify", Some("finished")));
	outcome(&mut daemon, &wakeup);
}
