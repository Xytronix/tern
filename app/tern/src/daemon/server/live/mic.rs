//! Microphone-only recordings share a pane's audio endpoints, not a call's
//! lifetime. Only the active viewer can record, and only while it shows the
//! pane. Keep the binding through the last samples before a close reply.

use stencil_encoding::base64::{Engine as _, STANDARD};

use super::*;
use crate::daemon::wire::{MicAsk, MicEvent, MicOp};

/// One recording per pane. A close can arrive while opening, for instance
/// when the user releases push-to-talk during a permission prompt.
pub(super) struct Recording {
	owner:   u64,
	stream:  String,
	opening: bool,
	closes:  usize,
}

impl Daemon {
	/// True only for the remote microphone whose user last typed here.
	fn mic_active(&self, pane: u64, owner: u64) -> bool {
		self.live.panes.get(&pane).and_then(|p| p.typist) == Some(owner)
			&& self.clients.get(&owner).is_some_and(|client| {
				hosts_audio(client)
					&& client.conn.version >= wire::MIC_STREAM_LEVEL
					&& client.view.shown.contains(&pane)
			})
	}

	/// Bind a fresh recording to a visible, microphone-capable endpoint.
	pub(super) fn mic_open(&mut self, pane: u64, stream: String, endpoint: &str, rate: u32) {
		let owner = endpoint
			.parse()
			.ok()
			.filter(|&id| self.mic_active(pane, id));
		let result = match owner {
			None => Err("no such active microphone endpoint"),
			Some(_) if self.live.panes[&pane].mic.is_some() => Err("a microphone is already open"),
			Some(_) if rate != stencil_term::MIC_RATE => Err("unsupported microphone rate"),
			Some(id) => Ok(id),
		};
		match result {
			Ok(owner) => {
				self.live.panes.entry(pane).or_default().mic =
					Some(Recording { owner, stream: stream.clone(), opening: true, closes: 0 });
				self.send(owner, &Reply::MicCall { pane, stream, ask: MicAsk::Open { rate } });
			},
			Err(error) => self.mic_reply(pane, &stream, MicOp::Open, Some(error)),
		}
	}

	/// Only send the first close to the owner. Repeated closes wait on the
	/// same flush, so no acknowledgement overtakes the tail of a word.
	pub(super) fn mic_close(&mut self, pane: u64, stream: String) {
		let Some(mic) = self
			.live
			.panes
			.get_mut(&pane)
			.and_then(|p| p.mic.as_mut())
			.filter(|mic| mic.stream == stream)
		else {
			self.mic_reply(pane, &stream, MicOp::Close, None);
			return;
		};
		mic.closes += 1;
		if mic.closes == 1 {
			let owner = mic.owner;
			let opening = mic.opening;
			self.send(owner, &Reply::MicCall { pane, stream, ask: MicAsk::Close });
			// A system permission prompt may not return. No audio has been
			// accepted yet, so cancellation needs no final flush.
			if opening {
				self.mic_end(pane, None, false);
			}
		}
	}

	/// Only the owner may answer an outstanding query for this stream.
	pub(in crate::daemon::server) fn mic_answered(
		&mut self,
		from: u64,
		pane: u64,
		stream: &str,
		op: MicOp,
		rate: u32,
		error: Option<&str>,
	) {
		let Some(mic) = self
			.live
			.panes
			.get_mut(&pane)
			.and_then(|p| p.mic.as_mut())
			.filter(|mic| mic.owner == from && mic.stream == stream)
		else {
			return;
		};
		match op {
			MicOp::Open if mic.opening => {
				if let Some(error) = error {
					self.mic_end(pane, Some(error), false);
				} else if rate != stencil_term::MIC_RATE {
					self.mic_end(pane, Some("unexpected microphone rate"), true);
				} else {
					mic.opening = false;
					self.mic_reply(pane, stream, op, None);
				}
			},
			// The local user may release before the program's close gets here.
			MicOp::Close => self.mic_end(pane, None, false),
			_ => {},
		}
	}

	/// A 50 ms packet holds at most 800 signed 16-bit samples. Keep the
	/// network leg binary; encode only for the program's JSON event.
	pub(in crate::daemon::server) fn mic_heard(
		&mut self,
		from: u64,
		pane: u64,
		stream: &str,
		event: MicEvent,
	) {
		let Some(mic) = self
			.live
			.panes
			.get(&pane)
			.and_then(|p| p.mic.as_ref())
			.filter(|mic| mic.owner == from && mic.stream == stream)
		else {
			return;
		};
		match event {
			MicEvent::Audio { pcm, level: rms } => {
				if mic.opening
					|| pcm.is_empty()
					|| pcm.len() > 1600
					|| !pcm.len().is_multiple_of(2)
					|| !rms.is_finite()
				{
					return;
				}
				self.live_tell(
					pane,
					&json!({
						"ev": "mic-audio", "stream": stream, "pcm": STANDARD.encode(pcm), "level": level(rms),
					}),
				);
			},
			MicEvent::Ended { error } => {
				self.mic_end(pane, Some(error.as_deref().unwrap_or("microphone stopped")), false)
			},
		}
	}

	/// An endpoint hidden, disconnected or no longer active must stop.
	pub(super) fn mic_check(&mut self, pane: u64) {
		if let Some(mic) = self.live.panes.get(&pane).and_then(|p| p.mic.as_ref())
			&& !self.mic_active(pane, mic.owner)
		{
			self.mic_end(pane, Some("the microphone viewer is no longer active"), true);
		}
	}

	/// A gone program must leave neither a recording nor input for its shell.
	pub(super) fn mic_drop(&mut self, pane: u64) {
		if let Some(mic) = self.live.panes.get_mut(&pane).and_then(|p| p.mic.take())
			&& mic.closes == 0
		{
			self.send(mic.owner, &Reply::MicCall { pane, stream: mic.stream, ask: MicAsk::Close });
		}
	}

	/// Settle pending opens and closes, or signal an unexpected stop.
	fn mic_end(&mut self, pane: u64, error: Option<&str>, stop: bool) {
		let Some(mic) = self.live.panes.get_mut(&pane).and_then(|p| p.mic.take()) else {
			return;
		};
		if stop && mic.closes == 0 && self.clients.contains_key(&mic.owner) {
			self.send(mic.owner, &Reply::MicCall {
				pane,
				stream: mic.stream.clone(),
				ask: MicAsk::Close,
			});
		}
		if mic.opening {
			self.mic_reply(pane, &mic.stream, MicOp::Open, error.or(Some("microphone closed")));
		} else if let Some(error) = error {
			self.live_tell(pane, &json!({"ev": "mic-ended", "stream": mic.stream, "error": error}));
		}
		for _ in 0..mic.closes {
			self.mic_reply(pane, &mic.stream, MicOp::Close, None);
		}
	}

	/// A successful open confirms the fixed speech format's rate.
	fn mic_reply(&mut self, pane: u64, stream: &str, op: MicOp, error: Option<&str>) {
		let mut reply = json!({"r": op.name(), "stream": stream});
		if let Some(error) = error {
			reply["error"] = json!(error);
		} else if op == MicOp::Open {
			reply["rate"] = json!(stencil_term::MIC_RATE);
		}
		if let Some(p) = self.panes.get_mut(&pane) {
			p.term.respond(|s| s.live_reply(&reply));
		}
	}
}
