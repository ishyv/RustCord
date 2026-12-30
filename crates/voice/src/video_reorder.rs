// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// file `crates/discord-voice/src/video_reorder.rs`.
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
<<<<<<< HEAD
// RustCord changes: the window holds a whole 1440p/4K keyframe (2048 packets, 2.5 MiB)
// while a hole in it is being repaired, instead of resetting (and requesting yet another
// large keyframe) once 512 packets or 512 KiB queue behind it; a repair for a hole that
// hasn't been played past is kept even just past its budget; repair statistics go to the
// receiver's 10 s summary.
//! Bounded RTP ordering before video reassembly. Only encrypted payloads are retained.
use std::{
    collections::{BTreeMap, VecDeque},
=======
// RustCord changes: the rules are WebRTC's, which Discord's own apps receive video with. A
// packet from the retransmission stream only fills a hole and never moves the window; a
// number far from the last one needs the packets after it to confirm it; a missing packet is
// asked for once per round trip, up to ten times, while the pictures behind it wait; a whole
// keyframe behind it ends that wait at once. The window holds a 1440p/4K keyframe.
//! Bounded RTP ordering before video reassembly. Only encrypted payloads are retained.
use std::{
    collections::BTreeMap,
    ops::RangeInclusive,
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098
    time::{Duration, Instant},
};

/// Matches the sender's fragment limit (`video::MAX_FRAGMENTS`): one complete access unit.
<<<<<<< HEAD
const MAX_PACKETS: u64 = 2048;
/// Above the largest accepted access unit (`video_receive::MAX_FRAME_BYTES`).
const MAX_BYTES: usize = 2 * 1024 * 1024 + 512 * 1024;
const MAX_PAYLOAD: usize = 4096;
const REPAIR_AGE: Duration = Duration::from_millis(120);
const MAX_REPAIR_AGE: Duration = Duration::from_millis(400);
const REPAIR_HEADROOM: Duration = Duration::from_millis(40);
const HISTORY_AGE: Duration = Duration::from_secs(1);
const REORDER_GRACE: Duration = Duration::from_millis(10);
const RETRY: Duration = Duration::from_millis(40);
const FEEDBACK_INTERVAL: Duration = Duration::from_millis(20);
const MAX_REQUESTS: usize = 64;
=======
const MAX_PACKETS: usize = 2048;
/// Above the largest accepted access unit (`video_receive::MAX_FRAME_BYTES`).
const MAX_BYTES: usize = 2 * 1024 * 1024 + 512 * 1024;
/// More missing packets than this aren't asked for: a new keyframe costs less.
const MAX_MISSING: usize = 512;
/// Numbers this close to the last one simply follow it.
const NEAR: RangeInclusive<u16> = 1..=64;
/// Packets in a row that show the video really goes on somewhere else in the numbering.
const CONFIRMED: usize = 3;
/// As many, when their pictures are older than what was taken already: those are late or
/// repeated packets, as long as anything else arrives between them.
const CONFIRMED_LATE: usize = 32;
/// Ten seconds of the 90 kHz video clock: pictures this much older are late ones.
const LATE: u32 = 900_000;
/// How long the pictures behind a missing packet wait for it. (Asking more than ten times
/// ends the wait too.)
const GIVE_UP: Duration = Duration::from_millis(1500);
const MAX_ATTEMPTS: u8 = 10;
const REORDER_GRACE: Duration = Duration::from_millis(10);
const FEEDBACK_INTERVAL: Duration = Duration::from_millis(20);
const MAX_REQUESTS: usize = 256;
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098

pub(super) struct Packet {
    pub sequence: u16,
    pub timestamp: u32,
    pub marker: bool,
<<<<<<< HEAD
    pub payload: Vec<u8>,
}

struct Missing {
    since: Instant,
    first_sent: Option<Instant>,
=======
    pub rotation: Option<u8>,
    pub payload: Vec<u8>,
}

/// What became of a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Taken {
    /// It has its place in the window.
    Queued,
    /// A duplicate, a repair nobody waits for, or a number that fits nowhere (yet).
    Ignored,
    /// The video went on somewhere else; what was unfinished is gone.
    Restarted,
}

struct Missing {
    since: Instant,
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098
    last_sent: Option<Instant>,
    attempts: u8,
}

<<<<<<< HEAD
#[derive(Default)]
// The receiver takes `repaired`, `expired_packets` and `late_packets` for its statistics;
// `response_ms` is read by the tests only.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct Window {
    next: Option<u64>,
    packets: BTreeMap<u64, Packet>,
    missing: BTreeMap<u64, Missing>,
    // Metadata only, so late authenticated repairs can inform subsequent holes without
    // resurrecting discarded pictures. Both item count and lifetime are bounded.
    expired: VecDeque<(u64, Missing)>,
    repair_age: Option<Duration>,
    bytes: usize,
    next_feedback: Option<Instant>,
    pub repaired: u64,
    pub expired_packets: u64,
    pub late_packets: u64,
    pub response_ms: u64,
}

impl Window {
    #[cfg(test)]
    pub fn budget_ms(&self) -> u64 {
        self.repair_age.unwrap_or(REPAIR_AGE).as_millis() as u64
    }
    fn prune_history(&mut self, now: Instant) {
        self.expired
            .retain(|(_, missing)| now.saturating_duration_since(missing.since) < HISTORY_AGE);
    }
    fn observe_repair(&mut self, missing: &Missing, now: Instant) {
        let Some(requested) = missing.first_sent else {
            return;
        };
        // This is an observed response to a requested hole, not a proven network RTT:
        // natural reordering and retransmission retries can also fill that hole.
        self.response_ms = self
            .response_ms
            .max(now.saturating_duration_since(requested).as_millis() as u64);
        let budget = (now.saturating_duration_since(missing.since) + REPAIR_HEADROOM)
            .clamp(REPAIR_AGE, MAX_REPAIR_AGE);
        self.repair_age = Some(self.repair_age.unwrap_or(REPAIR_AGE).max(budget));
    }
    /// Returns true when a resource/discontinuity bound forces reference-chain recovery.
    pub fn push(
        &mut self,
        sequence: u16,
        timestamp: u32,
        marker: bool,
        payload: &[u8],
        now: Instant,
    ) -> bool {
        self.prune_history(now);
        let next = *self.next.get_or_insert(u64::from(sequence));
        let distance = sequence.wrapping_sub(next as u16);
        if distance >= 32768 {
            let behind = u64::from((next as u16).wrapping_sub(sequence));
            if let Some(old) = next.checked_sub(behind)
                && let Some(index) = self.expired.iter().position(|(known, _)| *known == old)
            {
                let (_, missing) = self.expired.remove(index).expect("known expired hole");
                self.late_packets += 1;
                self.observe_repair(&missing, now);
            }
            return false;
        } // Old or duplicate, including expired RTX.
        let extended = next + u64::from(distance);
        if self.packets.contains_key(&extended) {
            return false;
        }
        // A repair for a hole still waiting to be played is taken even just past its
        // budget: `pop` hasn't given up on that picture yet, so it can still be complete.
        let reset = u64::from(distance) >= MAX_PACKETS
            || self.bytes + payload.len() > MAX_BYTES
            || payload.len() > MAX_PAYLOAD;
        if reset {
            self.packets.clear();
            self.missing.clear();
            self.expired.clear();
            self.bytes = 0;
            self.next = Some(extended);
            self.next_feedback = None;
        }
        if payload.len() > MAX_PAYLOAD {
            self.next = Some(extended + 1);
            return true;
        }
        for missing in self.next.unwrap()..extended {
            if !self.packets.contains_key(&missing) {
                self.missing.entry(missing).or_insert(Missing {
                    since: now,
                    first_sent: None,
                    last_sent: None,
                    attempts: 0,
                });
            }
        }
        if let Some(missing) = self.missing.remove(&extended) {
            self.repaired += 1;
            self.observe_repair(&missing, now);
        }
        self.bytes += payload.len();
        self.packets.insert(
            extended,
            Packet {
                sequence,
                timestamp,
                marker,
                payload: payload.to_vec(),
            },
        );
        reset
    }

    /// Ordered packets have no added delay. Holes start with 120 ms and learn from
    /// requested repairs up to 400 ms. Expiry advances even without new RTP.
    pub fn pop(&mut self, now: Instant) -> (Option<Packet>, bool) {
        self.prune_history(now);
        let Some(mut next) = self.next else {
            return (None, false);
        };
        let mut lost = false;
        if !self.packets.contains_key(&next) {
            let expired = self.missing.get(&next).is_some_and(|missing| {
                now.saturating_duration_since(missing.since)
                    >= self.repair_age.unwrap_or(REPAIR_AGE)
            });
            if !expired {
                return (None, false);
            }
            let Some((&first, _)) = self.packets.first_key_value() else {
                return (None, false);
            };
            next = first;
            while self
                .missing
                .first_key_value()
                .is_some_and(|(sequence, _)| *sequence < next)
            {
                let hole = self.missing.pop_first().expect("expired hole exists");
                self.expired_packets += 1;
                if self.expired.len() == MAX_PACKETS as usize {
                    self.expired.pop_front();
                }
                self.expired.push_back(hole);
            }
            lost = true;
        }
        let packet = self.packets.remove(&next).expect("ordered packet exists");
        self.bytes -= packet.payload.len();
        self.next = Some(next + 1);
        (Some(packet), lost)
    }

    /// RFC 4585 Generic NACK (FMT=1/PT=205). Ask only for observed holes, never
    /// advertise bandwidth. Three attempts per hole; at most 64 numbers per 20 ms.
    pub fn nack(&mut self, sender: u32, media: u32, now: Instant) -> Option<([u8; 8], Vec<u8>)> {
=======
/// The newest keyframe in the window.
struct Keyframe {
    start: u64,
    timestamp: u32,
    /// Everything from `start` up to here is known to have arrived.
    reached: u64,
}

#[derive(Default)]
pub(super) struct Window {
    /// The next number to hand on. Numbers are counted on past 65535.
    next: u64,
    /// The newest number so far; none before the first packet.
    newest: Option<u64>,
    /// The newest picture's timestamp.
    timestamp: u32,
    packets: BTreeMap<u64, Packet>,
    missing: BTreeMap<u64, Missing>,
    bytes: usize,
    keyframe: Option<Keyframe>,
    /// Packets in a row that follow each other, but not what was taken before.
    detour: Vec<Packet>,
    next_feedback: Option<Instant>,
    /// Statistics for the receiver's 10 s summary: holes filled, and holes given up.
    pub repaired: u64,
    pub expired_packets: u64,
}

impl Window {
    /// `recovered` packets came through the retransmission stream, under the number the
    /// sender says they had. That number can be anything (media servers also fill probes
    /// with old packets), so they only ever fill a hole.
    pub fn push(&mut self, packet: Packet, recovered: bool, now: Instant) -> Taken {
        let Some(newest) = self.newest else {
            if recovered {
                return Taken::Ignored;
            }
            self.next = u64::from(packet.sequence);
            self.timestamp = packet.timestamp;
            self.append(self.next, packet, now);
            return Taken::Queued;
        };
        let ahead = packet.sequence.wrapping_sub(newest as u16);
        let number = newest.checked_add_signed(i64::from(ahead as i16));
        if let Some(number) = number
            && self.missing.remove(&number).is_some()
        {
            self.repaired += 1;
            self.insert(number, packet);
        } else if recovered {
            return Taken::Ignored;
        } else if NEAR.contains(&ahead) {
            self.append(newest + u64::from(ahead), packet, now);
        } else if number.is_some_and(|number| (self.next..=newest).contains(&number)) {
            return Taken::Ignored; // Queued already.
        } else {
            return self.elsewhere(packet, newest, now);
        }
        if !recovered {
            self.detour.clear();
        }
        Taken::Queued
    }

    /// A number that doesn't follow the last one: after many lost packets, after the sender
    /// started its numbering anew, or for no reason at all. The packets after it tell.
    fn elsewhere(&mut self, packet: Packet, newest: u64, now: Instant) -> Taken {
        // Padding carries no picture, so it can't show where the video goes on.
        if packet.payload.is_empty() {
            return Taken::Ignored;
        }
        let ahead = packet.sequence.wrapping_sub(newest as u16) as i16 > 0;
        let age = self.timestamp.wrapping_sub(packet.timestamp);
        let late = age < LATE && !(ahead && age == 0);
        if self.detour.last().is_none_or(|last| !NEAR.contains(&packet.sequence.wrapping_sub(last.sequence))) {
            self.detour.clear();
        }
        self.detour.push(packet);
        if self.detour.len() < if late { CONFIRMED_LATE } else { CONFIRMED } {
            return Taken::Ignored;
        }
        let packets = std::mem::take(&mut self.detour);
        let lost = usize::from(packets[0].sequence.wrapping_sub(newest as u16)).saturating_sub(1);
        // Ahead: the lost ones may still be repaired, as long as they aren't too many.
        let restarts = !ahead || self.missing.len() + lost > MAX_MISSING;
        if restarts {
            *self = Self {
                repaired: self.repaired,
                expired_packets: self.expired_packets + self.missing.len() as u64,
                next_feedback: self.next_feedback,
                ..Self::default()
            };
        }
        for packet in packets {
            match self.newest {
                Some(newest) => {
                    let number = newest + u64::from(packet.sequence.wrapping_sub(newest as u16));
                    self.append(number, packet, now);
                }
                None => {
                    self.push(packet, false, now);
                }
            }
        }
        if restarts { Taken::Restarted } else { Taken::Queued }
    }

    /// The newest packet so far; numbers skipped on the way to it are missing.
    fn append(&mut self, number: u64, packet: Packet, now: Instant) {
        for missing in self.newest.map_or(number, |newest| newest + 1)..number {
            self.missing.insert(missing, Missing { since: now, last_sent: None, attempts: 0 });
        }
        self.newest = Some(number);
        if !packet.payload.is_empty() {
            self.timestamp = packet.timestamp;
        }
        self.insert(number, packet);
    }

    fn insert(&mut self, number: u64, packet: Packet) {
        if starts_keyframe(&packet.payload)
            && self.keyframe.as_ref().is_none_or(|known| known.start < number && known.timestamp != packet.timestamp)
        {
            self.keyframe = Some(Keyframe { start: number, timestamp: packet.timestamp, reached: number });
        }
        self.bytes += packet.payload.len();
        self.packets.insert(number, packet);
    }

    /// The next packet in order, and whether packets before it were given up. Ordered
    /// packets have no added delay; a hole is given up even without new packets.
    pub fn pop(&mut self, now: Instant) -> (Option<Packet>, bool) {
        let mut lost = false;
        if !self.packets.contains_key(&self.next) {
            let Some(&first) = self.packets.keys().next() else {
                return (None, false);
            };
            let Some(start) = self.whole_keyframe().or_else(|| self.hopeless(now).then_some(first)) else {
                return (None, false);
            };
            self.expired_packets += self.missing.range(..start).count() as u64;
            self.missing = self.missing.split_off(&start);
            let kept = self.packets.split_off(&start);
            self.bytes -= self.packets.values().map(|packet| packet.payload.len()).sum::<usize>();
            self.packets = kept;
            self.next = start;
            lost = true;
        }
        let packet = self.packets.remove(&self.next).expect("ordered packet exists");
        self.bytes -= packet.payload.len();
        self.next += 1;
        (Some(packet), lost)
    }

    /// Where a keyframe starts that has arrived whole: it needs nothing from before it.
    fn whole_keyframe(&mut self) -> Option<u64> {
        let keyframe = self.keyframe.as_mut().filter(|keyframe| keyframe.start > self.next)?;
        while let Some(packet) = self.packets.get(&keyframe.reached) {
            if !packet.payload.is_empty() {
                if packet.timestamp != keyframe.timestamp {
                    return None; // Its last packet carried no marker: not whole.
                }
                if packet.marker {
                    // An access unit delimiter can come before the parameter sets.
                    let first = (self.next + 1..keyframe.start)
                        .rev()
                        .take_while(|number| {
                            self.packets.get(number).is_some_and(|packet| {
                                packet.timestamp == keyframe.timestamp && !packet.payload.is_empty()
                            })
                        })
                        .last();
                    return Some(first.unwrap_or(keyframe.start));
                }
            }
            keyframe.reached += 1;
        }
        None
    }

    /// The first missing packet won't come any more, or too much waits behind it.
    fn hopeless(&self, now: Instant) -> bool {
        self.bytes > MAX_BYTES
            || self.packets.len() > MAX_PACKETS
            || self.missing.get(&self.next).is_none_or(|missing| {
                missing.attempts > MAX_ATTEMPTS || now.saturating_duration_since(missing.since) >= GIVE_UP
            })
    }

    /// How long a missing packet has been holding the video back.
    pub fn held_back(&self, now: Instant) -> Duration {
        if self.packets.is_empty() {
            return Duration::ZERO;
        }
        self.missing.get(&self.next).map_or(Duration::ZERO, |missing| now.saturating_duration_since(missing.since))
    }

    /// RFC 4585 Generic NACK (FMT=1/PT=205). Ask only for observed holes, never advertise
    /// bandwidth: each hole once per `round_trip`, at most 256 numbers per 20 ms.
    pub fn nack(&mut self, sender: u32, media: u32, round_trip: Duration, now: Instant) -> Option<([u8; 8], Vec<u8>)> {
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098
        if self.next_feedback.is_some_and(|at| now < at) {
            return None;
        }
        let mut requests = Vec::new();
        for (&sequence, missing) in &mut self.missing {
<<<<<<< HEAD
            let age = now.saturating_duration_since(missing.since);
            if age < REORDER_GRACE
                || age >= self.repair_age.unwrap_or(REPAIR_AGE)
                || missing.attempts >= 3
                || missing
                    .last_sent
                    .is_some_and(|at| now.saturating_duration_since(at) < RETRY)
            {
                continue;
            }
            requests.push(sequence as u16);
            missing.first_sent.get_or_insert(now);
            missing.last_sent = Some(now);
            missing.attempts += 1;
=======
            if missing.attempts > MAX_ATTEMPTS
                || now.saturating_duration_since(missing.since) < REORDER_GRACE
                || missing.last_sent.is_some_and(|at| now.saturating_duration_since(at) < round_trip)
            {
                continue;
            }
            // (The eleventh time, the wait for the tenth answer is over.)
            missing.attempts += 1;
            if missing.attempts > MAX_ATTEMPTS {
                continue;
            }
            requests.push(sequence as u16);
            missing.last_sent = Some(now);
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098
            if requests.len() == MAX_REQUESTS {
                break;
            }
        }
        if requests.is_empty() {
            return None;
        }
        self.next_feedback = Some(now + FEEDBACK_INTERVAL);
        let mut body = media.to_be_bytes().to_vec();
        let mut at = 0;
        while at < requests.len() {
            let pid = requests[at];
            at += 1;
            let mut mask = 0u16;
            while at < requests.len() {
                let distance = requests[at].wrapping_sub(pid);
                if distance > 16 {
                    break;
                }
                mask |= 1 << (distance - 1);
                at += 1;
            }
            body.extend_from_slice(&pid.to_be_bytes());
            body.extend_from_slice(&mask.to_be_bytes());
        }
        let mut header = [0x81, 205, 0, 0, 0, 0, 0, 0];
        header[2..4].copy_from_slice(&((body.len() / 4 + 1) as u16).to_be_bytes());
        header[4..].copy_from_slice(&sender.to_be_bytes());
        Some((header, body))
    }
}

<<<<<<< HEAD
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_requested_repair_teaches_subsequent_holes_without_replaying_old_pictures() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut window = Window::default();
        window.push(65534, 1, true, &[1], at(0));
        window.pop(at(0));
        window.push(0, 3, true, &[3], at(10));
        assert!(window.nack(7, 9, at(20)).is_some());
        assert!(window.pop(at(130)).1);
        assert_eq!(window.expired_packets, 1);
        window.push(65535, 2, true, &[2], at(190));
        assert!(window.pop(at(190)).0.is_none());
        assert_eq!(
            (window.late_packets, window.response_ms, window.budget_ms()),
            (1, 170, 220)
        );
        window.push(65535, 2, true, &[2], at(191)); // Duplicate late RTX cannot train twice.
        assert_eq!(window.late_packets, 1);
        window.push(1, 4, true, &[4], at(200));
        assert_eq!(window.pop(at(200)).0.unwrap().sequence, 1); // Intact packets never wait.
        window.push(3, 6, true, &[6], at(210));
        assert!(window.nack(7, 9, at(230)).is_some());
        assert!(window.pop(at(350)).0.is_none());
        window.push(2, 5, true, &[5], at(390));
        for sequence in [2, 3] {
            let (packet, lost) = window.pop(at(390));
            assert_eq!(packet.unwrap().sequence, sequence);
            assert!(!lost);
        }
        assert_eq!(window.repaired, 1);
    }
    #[test]
    fn repair_learning_requires_a_request_and_retains_bounded_expiring_metadata() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut window = Window::default();
        window.push(1, 1, true, &[1], at(0));
        window.pop(at(0));
        window.push(3, 3, true, &[3], at(0));
        window.pop(at(120));
        window.push(2, 2, true, &[2], at(500)); // No NACK was sent for this hole.
        assert_eq!(window.budget_ms(), 120);
        window.push(5, 5, true, &[5], at(500));
        window.nack(7, 9, at(520)).unwrap();
        window.pop(at(620));
        window.push(4, 4, true, &[4], at(1100));
        assert_eq!((window.response_ms, window.budget_ms()), (580, 400));
        // Even an observed longer response cannot make unrecoverable holes wait forever.
        for n in 0..3u16 {
            let now = at(1200 + u64::from(n) * 401);
            let first = 6 + n * 511;
            window.push(first + 510, 6, true, &[6], now);
            window.nack(7, 9, now + REORDER_GRACE).unwrap();
            assert!(
                window
                    .pop(now + MAX_REPAIR_AGE - Duration::from_millis(1))
                    .0
                    .is_none()
            );
            assert!(window.pop(now + MAX_REPAIR_AGE).1);
            assert!(window.expired.len() <= MAX_PACKETS as usize);
            assert_eq!(window.bytes, 0);
        }
        window.pop(at(4000));
        assert!(window.expired.is_empty());
        window.push(10, 1, true, &[1], at(4000));
        assert_eq!(window.budget_ms(), 400);
    }
    #[test]
    fn ordering_crosses_timestamps_and_sequence_wrap_without_delaying_intact_packets() {
        let now = Instant::now();
        let mut window = Window::default();
        assert!(!window.push(65534, 1, true, &[1], now));
        assert_eq!(window.pop(now).0.unwrap().sequence, 65534);
        window.push(1, 3, true, &[4], now);
        window.push(0, 2, true, &[3], now);
        assert!(window.pop(now).0.is_none());
        assert!(window.nack(7, 9, now).is_none());
        let (header, body) = window.nack(7, 9, now + REORDER_GRACE).unwrap();
        assert_eq!(header, [0x81, 205, 0, 3, 0, 0, 0, 7]);
        assert_eq!(body, [0, 0, 0, 9, 255, 255, 0, 0]);
        window.push(65535, 1, true, &[2], now + RETRY);
        for sequence in [65535, 0, 1] {
            let (packet, lost) = window.pop(now + RETRY);
            assert_eq!(packet.unwrap().sequence, sequence);
            assert!(!lost);
        }
        assert_eq!(window.repaired, 2);
        assert!(window.nack(7, 9, now + RETRY).is_none());
        assert!(!window.push(65535, 1, true, &[9], now + RETRY));
        assert!(window.pop(now + RETRY).0.is_none());
    }
    #[test]
    fn timer_expires_unrepairable_holes_and_retries_stop() {
        let now = Instant::now();
        let mut window = Window::default();
        window.push(1, 1, true, &[1], now);
        window.pop(now);
        window.push(4, 2, true, &[4], now);
        for ms in [10, 50, 90] {
            let (header, body) = window.nack(7, 9, now + Duration::from_millis(ms)).unwrap();
            assert_eq!(&header[..4], &[0x81, 205, 0, 3]);
            assert_eq!(body, [0, 0, 0, 9, 0, 2, 0, 1]); // PID 2, BLP requests 3.
            assert!(
                window
                    .nack(7, 9, now + Duration::from_millis(ms + 1))
                    .is_none()
            );
        }
        assert!(
            window
                .pop(now + REPAIR_AGE - Duration::from_millis(1))
                .0
                .is_none()
        );
        let (packet, lost) = window.pop(now + REPAIR_AGE);
        assert!(lost);
        assert_eq!(packet.unwrap().sequence, 4);
        assert!(window.nack(7, 9, now + REPAIR_AGE).is_none());
        window.push(2, 1, true, &[2], now + REPAIR_AGE);
        assert!(window.pop(now + REPAIR_AGE).0.is_none());
    }
    #[test]
    fn a_repair_just_past_its_budget_still_completes_a_waiting_picture() {
        let now = Instant::now();
        let mut window = Window::default();
        window.push(1, 1, true, &[1], now);
        window.pop(now);
        window.push(3, 3, true, &[3], now);
        window.nack(7, 9, now + REORDER_GRACE).unwrap();
        // The hole's budget ran out, but nothing has popped past it yet.
        window.push(2, 2, true, &[2], now + REPAIR_AGE + Duration::from_millis(5));
        for sequence in [2, 3] {
            let (packet, lost) = window.pop(now + REPAIR_AGE + Duration::from_millis(5));
            assert_eq!(packet.unwrap().sequence, sequence);
            assert!(!lost);
        }
        assert_eq!(window.repaired, 1);
    }
    #[test]
    fn memory_discontinuity_and_feedback_are_bounded() {
        let now = Instant::now();
        let mut window = Window::default();
        window.push(0, 1, false, &[1], now);
        window.pop(now);
        let payload = vec![1; MAX_PAYLOAD];
        let fill = (MAX_BYTES / MAX_PAYLOAD) as u16;
        for sequence in 2..2 + fill {
            assert!(!window.push(sequence, 1, false, &payload, now));
        }
        assert_eq!(window.bytes, MAX_BYTES);
        assert!(window.push(2 + fill, 1, true, &payload, now));
        assert_eq!(window.bytes, MAX_PAYLOAD);
        assert_eq!(window.pop(now).0.unwrap().sequence, 2 + fill);
        let next = 3 + fill;
        let far = next + MAX_PACKETS as u16;
        assert!(window.push(far, 2, true, &[1], now));
        window.pop(now);
        window.push(far + MAX_PACKETS as u16, 3, true, &[1], now);
        let (_, body) = window.nack(7, 9, now + REORDER_GRACE).unwrap();
        assert!(body.len() <= 4 + MAX_REQUESTS * 4);
        assert!(window.missing.len() < MAX_PACKETS as usize);
        assert!(window.push(
            far + MAX_PACKETS as u16 + 1,
            3,
            true,
            &vec![1; MAX_PAYLOAD + 1],
            now
        ));
        assert_eq!(window.bytes, 0);
        assert!(window.missing.is_empty());
=======
/// The packet with a keyframe's parameter sets, alone or packed together (STAP-A). They come
/// before every keyframe and aren't encrypted.
pub(super) fn starts_keyframe(payload: &[u8]) -> bool {
    const PARAMETERS: u8 = 7;
    match payload.first().map(|header| header & 0x1f) {
        Some(PARAMETERS) => true,
        Some(24) => {
            let mut rest = &payload[1..];
            while let [high, low, inner @ ..] = rest {
                let size = usize::from(u16::from_be_bytes([*high, *low]));
                match inner.first() {
                    Some(header) if header & 0x1f == PARAMETERS => return true,
                    Some(_) if size > 0 && size <= inner.len() => rest = &inner[size..],
                    _ => break,
                }
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RTT: Duration = Duration::from_millis(100);

    fn packet(sequence: u16, timestamp: u32, payload: &[u8]) -> Packet {
        Packet { sequence, timestamp, marker: true, rotation: None, payload: payload.to_vec() }
    }
    fn popped(window: &mut Window, now: Instant) -> Vec<u16> {
        std::iter::from_fn(|| window.pop(now).0).map(|packet| packet.sequence).collect()
    }
    /// A window that handed on `sequence`, whose picture had `timestamp`.
    fn after(sequence: u16, timestamp: u32, now: Instant) -> Window {
        let mut window = Window::default();
        assert_eq!(window.push(packet(sequence, timestamp, &[0x41]), false, now), Taken::Queued);
        assert_eq!(popped(&mut window, now), [sequence]);
        window
    }

    #[test]
    fn ordering_crosses_timestamps_and_sequence_wrap_without_delaying_intact_packets() {
        let now = Instant::now();
        let mut window = after(65534, 1, now);
        window.push(packet(1, 3, &[4]), false, now);
        window.push(packet(0, 2, &[3]), false, now);
        assert!(window.pop(now).0.is_none());
        assert!(window.nack(7, 9, RTT, now).is_none());
        let (header, body) = window.nack(7, 9, RTT, now + REORDER_GRACE).unwrap();
        assert_eq!(header, [0x81, 205, 0, 3, 0, 0, 0, 7]);
        assert_eq!(body, [0, 0, 0, 9, 255, 255, 0, 0]);
        assert_eq!(window.push(packet(65535, 1, &[2]), true, now), Taken::Queued);
        assert_eq!(popped(&mut window, now), [65535, 0, 1]);
        assert_eq!((window.repaired, window.expired_packets), (2, 0));
        assert!(window.nack(7, 9, RTT, now + RTT * 2).is_none());
        // Once more is a duplicate, whichever way it comes.
        for recovered in [true, false] {
            assert_eq!(window.push(packet(65535, 1, &[9]), recovered, now), Taken::Ignored);
        }
        assert!(window.pop(now).0.is_none());
    }

    #[test]
    fn a_missing_packet_is_asked_for_once_per_round_trip_and_then_given_up() {
        let start = Instant::now();
        let mut window = after(1, 1, start);
        window.push(packet(4, 2, &[4]), false, start);
        let mut asked = Vec::new();
        for ms in (0..1200).step_by(5) {
            if let Some((_, body)) = window.nack(7, 9, RTT, start + Duration::from_millis(ms)) {
                assert_eq!(body, [0, 0, 0, 9, 0, 2, 0, 1]); // PID 2, BLP requests 3.
                assert!(window.pop(start + Duration::from_millis(ms)).0.is_none());
                asked.push(ms);
            }
        }
        assert_eq!(asked, (0..10).map(|n| 10 + n * 100).collect::<Vec<_>>());
        // Nobody answered the tenth time either.
        let (packet_4, lost) = window.pop(start + Duration::from_millis(1200));
        assert_eq!((packet_4.unwrap().sequence, lost, window.expired_packets), (4, true, 2));
        // What nobody asks for (no round trip is known, no answers) doesn't wait forever.
        let mut window = after(1, 1, start);
        window.push(packet(3, 2, &[4]), false, start);
        assert!(window.pop(start + GIVE_UP - Duration::from_millis(1)).0.is_none());
        assert_eq!(window.held_back(start + Duration::from_millis(700)), Duration::from_millis(700));
        assert!(window.pop(start + GIVE_UP).1);
        assert_eq!(window.held_back(start + GIVE_UP), Duration::ZERO);
    }

    /// What froze video from phones: one retransmitted packet with a number that had nothing
    /// to do with the video's moved the window hundreds of packets ahead, and every real
    /// packet after it counted as an old one.
    #[test]
    fn a_retransmission_never_moves_the_window() {
        let now = Instant::now();
        for far in [1u16, 2, 64, 738, 2047, 2048, 9000, 32767, 32768, 60000] {
            let mut window = after(500, 1, now);
            for sequence in 501..=520u16 {
                assert_eq!(window.push(packet(sequence.wrapping_add(far), 5, &[1]), true, now), Taken::Ignored);
                window.push(packet(sequence, u32::from(sequence), &[1]), false, now);
                assert_eq!(popped(&mut window, now), [sequence], "{far} ahead");
            }
            assert!(window.missing.is_empty() && window.nack(7, 9, RTT, now + RTT).is_none());
        }
        // Nor does it start one.
        let mut window = Window::default();
        assert_eq!(window.push(packet(9, 1, &[1]), true, now), Taken::Ignored);
        assert_eq!(window.push(packet(5, 1, &[1]), false, now), Taken::Queued);
        assert_eq!(popped(&mut window, now), [5]);
    }

    #[test]
    fn a_stray_number_is_ignored_but_a_new_numbering_is_followed() {
        let now = Instant::now();
        for far in [70u16, 738, 9000, 32767, 32768, 40000, 65000] {
            // One packet with a number from elsewhere, and padding from there, change nothing.
            let mut window = after(500, 1, now);
            assert_eq!(window.push(packet(500 + 1, 2, &[1]), false, now), Taken::Queued);
            assert_eq!(window.push(packet(500u16.wrapping_add(far), 3, &[1]), false, now), Taken::Ignored);
            for n in 1..9 {
                assert_eq!(window.push(packet(500u16.wrapping_add(far + n), 3, &[]), false, now), Taken::Ignored);
            }
            assert_eq!(window.push(packet(500 + 2, 3, &[1]), false, now), Taken::Queued);
            assert_eq!(popped(&mut window, now), [501, 502], "{far}");
            assert!(window.missing.is_empty());

            // Three in a row are the video, and nothing of it is lost.
            let first = 500u16.wrapping_add(far);
            let results: Vec<_> = (0..4)
                .map(|n| window.push(packet(first.wrapping_add(n), 4 + u32::from(n), &[1]), false, now))
                .collect();
            let repairable = usize::from(far) <= MAX_MISSING;
            let confirmed = if repairable { Taken::Queued } else { Taken::Restarted };
            assert_eq!(results, [Taken::Ignored, Taken::Ignored, confirmed, Taken::Queued], "{far}");
            let later = if repairable { now + GIVE_UP } else { now };
            let expected: Vec<_> = (0..4).map(|n| first.wrapping_add(n)).collect();
            assert_eq!(popped(&mut window, later), expected, "{far}");
        }
    }

    #[test]
    fn late_packets_do_not_turn_the_window_back() {
        let now = Instant::now();
        let mut window = after(1000, 900_000, now);
        for sequence in 1001..1100 {
            window.push(packet(sequence, 900_000 + u32::from(sequence), &[1]), false, now);
        }
        assert_eq!(popped(&mut window, now).len(), 99);
        // A burst that comes a second time, with the video going on in between.
        for round in 0..4 {
            for sequence in 1000..1030 {
                assert_eq!(window.push(packet(sequence, 900_000 + u32::from(sequence), &[1]), false, now), Taken::Ignored);
            }
            assert_eq!(window.push(packet(1100 + round, 902_100, &[1]), false, now), Taken::Queued);
            assert_eq!(popped(&mut window, now), [1100 + round]);
        }
        // Nothing else comes any more: then that is where the video goes on.
        let taken: Vec<_> = (0..40).map(|n| window.push(packet(1000 + n, 900_000, &[1]), false, now)).collect();
        assert_eq!(taken.iter().position(|taken| *taken == Taken::Restarted), Some(CONFIRMED_LATE - 1));
        assert_eq!(popped(&mut window, now).len(), 40);
    }

    #[test]
    fn a_whole_keyframe_ends_the_wait_for_older_packets() {
        let now = Instant::now();
        let sps = [0x67, 1];
        for (delimiter, start) in [(false, 5), (true, 4)] {
            let mut window = after(1, 1, now);
            window.push(packet(3, 2, &[0x41]), false, now); // 2 is missing.
            let mut keyframe = vec![(5, sps.to_vec()), (6, vec![0x68]), (7, vec![0x7c, 0x85]), (8, vec![0x7c, 0x45])];
            window.push(packet(4, if delimiter { 9 } else { 2 }, &[0x09]), false, now);
            keyframe.rotate_left(1); // The parameter sets come last this time.
            for (sequence, payload) in keyframe {
                assert!(window.pop(now).0.is_none());
                let mut part = packet(sequence, 9, &payload);
                part.marker = sequence == 8;
                window.push(part, false, now);
            }
            let (first, lost) = window.pop(now);
            assert_eq!((first.unwrap().sequence, lost), (start, true));
            assert_eq!(popped(&mut window, now), (start + 1..=8).collect::<Vec<_>>());
            assert_eq!(window.expired_packets, 1);
            assert_eq!((window.bytes, window.missing.len()), (0, 0));
        }
        // One with a hole of its own doesn't.
        let mut window = after(1, 1, now);
        for (sequence, payload) in [(3, vec![0x41]), (4, sps.to_vec()), (6, vec![0x65])] {
            window.push(packet(sequence, u32::from(sequence).min(4), &payload), false, now);
        }
        window.packets.get_mut(&4).unwrap().marker = false;
        assert!(window.pop(now).0.is_none());
        // Its repair comes before the older one's.
        let mut repair = packet(5, 4, &[0x68]);
        repair.marker = false;
        assert_eq!(window.push(repair, true, now), Taken::Queued);
        assert_eq!(popped(&mut window, now), [4, 5, 6]);
    }

    #[test]
    fn parameter_sets_are_recognised_alone_and_packed() {
        assert!(starts_keyframe(&[0x67, 1, 2]));
        assert!(starts_keyframe(&[0x78, 0, 2, 0x67, 1, 0, 1, 0x68]));
        assert!(starts_keyframe(&[0x78, 0, 2, 0x09, 0xf0, 0, 2, 0x67, 1]));
        for other in [&[][..], &[0x41, 7], &[0x65], &[0x7c, 0x85, 0x67], &[0x78], &[0x78, 0], &[0x78, 0, 0], &[0x78, 0, 9, 0x68], &[0x78, 0, 1, 0x68, 0]] {
            assert!(!starts_keyframe(other), "{other:x?}");
        }
    }

    #[test]
    fn memory_and_requests_are_bounded() {
        let now = Instant::now();
        let mut window = after(0, 1, now);
        // Everything behind the hole waits until too much does; then it plays on without it.
        let payload = vec![1; 4096];
        let fill = (MAX_BYTES / payload.len()) as u16;
        for sequence in 2..2 + fill {
            window.push(packet(sequence, 1, &payload), false, now);
            assert!(window.pop(now).0.is_none());
        }
        window.push(packet(2 + fill, 1, &payload), false, now);
        assert_eq!(popped(&mut window, now).len(), usize::from(fill) + 1);
        assert_eq!((window.bytes, window.packets.len()), (0, 0));
        // As many small ones as a picture may have.
        let mut window = after(0, 1, now);
        for sequence in 2..2 + MAX_PACKETS as u16 {
            window.push(packet(sequence, 1, &[1]), false, now);
            assert!(window.pop(now).0.is_none());
        }
        window.push(packet(2 + MAX_PACKETS as u16, 1, &[1]), false, now);
        assert_eq!(popped(&mut window, now).len(), MAX_PACKETS + 1);
        // Losses beyond a few hundred packets aren't asked for one by one.
        let mut window = after(0, 1, now);
        for sequence in (64..=MAX_MISSING as u16).step_by(64) {
            window.push(packet(sequence, 1, &[1]), false, now);
        }
        assert_eq!(window.missing.len(), MAX_MISSING - 8);
        let asked = [1, 2, 3].map(|round| {
            window.nack(7, 9, RTT, now + FEEDBACK_INTERVAL * round).map_or(0, |(_, body)| {
                assert!(body.len() <= 4 + MAX_REQUESTS * 4);
                body[4..].chunks(4).map(|nack| 1 + u16::from_be_bytes([nack[2], nack[3]]).count_ones() as usize).sum()
            })
        });
        assert_eq!(asked, [MAX_REQUESTS, MAX_MISSING - 8 - MAX_REQUESTS, 0]);
        let far = MAX_MISSING as u16 + 200;
        let taken: Vec<_> = (0..3).map(|n| window.push(packet(far + n, 2, &[1]), false, now)).collect();
        assert_eq!(taken.last(), Some(&Taken::Restarted));
        assert!(window.missing.is_empty());
        assert_eq!(window.expired_packets as usize, MAX_MISSING - 8);
>>>>>>> d2b9163d553fe88729e97638dfc293ba4bcd3098
    }
}
