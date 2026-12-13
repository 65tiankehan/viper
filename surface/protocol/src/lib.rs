//! A **surface** is a rectangle of pixels that something outside the game draws and the game shows
//! (the phone screen first). The producer can be anything: a Chromium (CEF) host, a Servo host, an
//! Android emulator bridge, a native app. Producer and game share one memory region:
//!
//! ```text
//! [ header: 4096 B ][ input ring ][ msg ring → producer ][ msg ring → consumer ][ 3 frame buffers ]
//! ```
//!
//! * **Frames**: triple-buffered BGRA8 (premultiplied alpha, sRGB, rows top to bottom, stride
//!   `max_width * 4`). The producer paints its back buffer and [`Region::publish`]es it; the consumer
//!   [`Region::acquire`]s the newest frame. Neither side ever waits for the other.
//! * **Input**: the consumer pushes fixed 32-byte [`InputEvent`]s (pointer, touch, keys, text, pad
//!   navigation, focus); the producer pops them.
//! * **Messages**: two byte rings of length-prefixed messages (UTF-8 JSON by convention), one each
//!   way: the page/app's bridge to the mod that owns the surface.
//! * **Control**: the consumer asks for a size and says whether the surface is visible; both sides
//!   bump heartbeats so either can tell the other has gone.
//!
//! All cross-process state is atomics in the header; offsets are from the region's start; all
//! integers little-endian. See `surface/PROTOCOL.md` for the full contract.

#![cfg_attr(not(feature = "std"), no_std)]

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

#[cfg(feature = "std")]
mod file;
#[cfg(feature = "std")]
pub use file::MappedRegion;

/// `"VSRF"`.
pub const MAGIC: u32 = u32::from_le_bytes(*b"VSRF");
pub const VERSION: u32 = 1;
pub const HEADER_SIZE: usize = 4096;
/// Bytes per pixel (BGRA8).
pub const BPP: usize = 4;
/// Input ring capacity in events (power of two).
pub const INPUT_CAPACITY: u32 = 1024;
/// Each message ring's capacity in bytes (power of two).
pub const MSG_RING_BYTES: u32 = 256 * 1024;
/// Largest single message.
pub const MAX_MESSAGE: usize = 64 * 1024;

const FRESH: u32 = 4;

/// Producer lifecycle ([`Header::producer_state`]).
pub mod state {
    pub const STARTING: u32 = 0;
    pub const RUNNING: u32 = 1;
    pub const EXITED: u32 = 2;
    pub const FAILED: u32 = 3;
}

/// One frame buffer's metadata, written by the producer before it publishes the buffer.
#[repr(C)]
pub struct SlotMeta {
    pub width: AtomicU32,
    pub height: AtomicU32,
    /// Dirty rectangle relative to the previous publish (x, y, w, h). A consumer that skipped
    /// publishes (seq jumped by more than one) must treat the whole frame as dirty.
    pub dirty: [AtomicU32; 4],
    pub seq: AtomicU64,
}

#[repr(C)]
pub struct Ring {
    pub offset: AtomicU64,
    /// Events (input ring) or bytes (message rings).
    pub capacity: AtomicU32,
    /// Writer's position (free-running; index = head % capacity).
    pub head: AtomicU32,
    /// Reader's position.
    pub tail: AtomicU32,
    pub _pad: AtomicU32,
}

/// The region's first bytes. Fields marked (P) are written by the producer, (C) by the consumer,
/// (init) once by whoever creates the region.
#[repr(C)]
pub struct Header {
    pub magic: AtomicU32,   // (init) MAGIC, written last
    pub version: AtomicU32, // (init)
    pub region_size: AtomicU64,
    pub max_width: AtomicU32,
    pub max_height: AtomicU32,
    pub buffers_offset: AtomicU64, // (init) 3 buffers of max_width*max_height*4, back to back
    pub slots: [SlotMeta; 3],
    /// Triple-buffer exchange: bits 0..2 a buffer index, bit 2 = holds an unread frame.
    pub middle: AtomicU32,
    pub producer_back: AtomicU32,  // (P) buffer the producer paints next
    pub consumer_front: AtomicU32, // (C) buffer the consumer reads
    pub producer_state: AtomicU32, // (P) see `state`
    pub producer_pid: AtomicU32,   // (P)
    pub _pad0: AtomicU32,
    pub producer_heartbeat_ms: AtomicU64, // (P) monotonic ms, bumped at least once a second
    pub consumer_heartbeat_ms: AtomicU64, // (C)
    pub requested_width: AtomicU32,       // (C) 0 = producer's choice
    pub requested_height: AtomicU32,      // (C)
    pub visible: AtomicU32,               // (C) 1 while shown; producers may throttle when 0
    pub focused: AtomicU32,               // (C) 1 while the surface takes input
    pub publish_seq: AtomicU64,           // (P) publishes so far
    pub input: Ring,                      // C → P, InputEvent
    pub to_producer: Ring,                // C → P, messages
    pub to_consumer: Ring,                // P → C, messages
}

const _: () = assert!(core::mem::size_of::<Header>() <= HEADER_SIZE);

/// Input from the game to the surface. Coordinates are surface pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputEvent {
    pub kind: u32,
    /// Modifier bits ([`modifiers`]).
    pub modifiers: u32,
    pub a: i32,
    pub b: i32,
    pub c: i32,
    pub d: i32,
    pub time_ms: u64,
}

const _: () = assert!(core::mem::size_of::<InputEvent>() == 32);

/// [`InputEvent::kind`] values and what `a..d` mean.
pub mod kind {
    /// a,b = x,y
    pub const POINTER_MOVE: u32 = 1;
    /// a,b = x,y; c = button (0 left, 1 right, 2 middle)
    pub const POINTER_DOWN: u32 = 2;
    pub const POINTER_UP: u32 = 3;
    /// a,b = x,y; c,d = dx,dy (pixels, +y scrolls down)
    pub const WHEEL: u32 = 4;
    /// a,b = x,y; c = finger id
    pub const TOUCH_DOWN: u32 = 5;
    pub const TOUCH_MOVE: u32 = 6;
    pub const TOUCH_UP: u32 = 7;
    /// a = Windows virtual-key code, b = scan code, c = 1 if auto-repeat
    pub const KEY_DOWN: u32 = 8;
    pub const KEY_UP: u32 = 9;
    /// a = Unicode scalar value (text input, after the key mapping)
    pub const CHAR: u32 = 10;
    /// a = one of [`super::nav`]: pad/arrow navigation the producer maps to focus moves
    pub const NAV: u32 = 11;
    /// a = 1 gained / 0 lost
    pub const FOCUS: u32 = 12;
}

/// [`kind::NAV`] directions.
pub mod nav {
    pub const UP: i32 = 0;
    pub const DOWN: i32 = 1;
    pub const LEFT: i32 = 2;
    pub const RIGHT: i32 = 3;
    pub const SELECT: i32 = 4;
    pub const BACK: i32 = 5;
    pub const HOME: i32 = 6;
    pub const TAB_NEXT: i32 = 7;
    pub const TAB_PREV: i32 = 8;
}

pub mod modifiers {
    pub const SHIFT: u32 = 1;
    pub const CTRL: u32 = 2;
    pub const ALT: u32 = 4;
    pub const META: u32 = 8;
}

/// Where everything sits in a region with the given capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub max_width: u32,
    pub max_height: u32,
    pub input_offset: usize,
    pub to_producer_offset: usize,
    pub to_consumer_offset: usize,
    pub buffers_offset: usize,
    pub buffer_size: usize,
    pub size: usize,
}

impl Layout {
    pub const fn new(max_width: u32, max_height: u32) -> Layout {
        let input_offset = HEADER_SIZE;
        let to_producer_offset = input_offset + INPUT_CAPACITY as usize * 32;
        let to_consumer_offset = to_producer_offset + MSG_RING_BYTES as usize;
        let buffers_offset = align(to_consumer_offset + MSG_RING_BYTES as usize, 4096);
        let buffer_size = align(max_width as usize * max_height as usize * BPP, 4096);
        Layout {
            max_width,
            max_height,
            input_offset,
            to_producer_offset,
            to_consumer_offset,
            buffers_offset,
            buffer_size,
            size: buffers_offset + 3 * buffer_size,
        }
    }
}

const fn align(v: usize, a: usize) -> usize {
    (v + a - 1) / a * a
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    TooSmall,
    BadMagic,
    BadVersion(u32),
    Corrupt,
}

/// A newly published frame the consumer now holds (until its next successful [`Region::acquire`]).
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub buffer: u32,
    pub width: u32,
    pub height: u32,
    /// Bytes per row (`max_width * 4`).
    pub stride: usize,
    /// x, y, w, h; the whole frame when publishes were skipped.
    pub dirty: [u32; 4],
    pub seq: u64,
}

/// A view of a mapped region. It doesn't own the memory: the caller keeps the mapping alive and
/// both processes access it only through these methods (atomics + buffers they own at the time).
pub struct Region {
    base: *mut u8,
    len: usize,
    last_seq: u64,
}

// The region is shared memory accessed through atomics; ownership of buffers follows the protocol.
unsafe impl Send for Region {}

impl Region {
    /// Lays out a fresh region in `base[..len]` (zeroed or not) and returns it. Called by whoever
    /// creates the mapping, before the other side opens it.
    ///
    /// # Safety
    /// `base` must be valid for reads and writes of `len` bytes, 8-aligned, for the view's life.
    pub unsafe fn init(base: *mut u8, len: usize, max_width: u32, max_height: u32) -> Result<Region, OpenError> {
        let l = Layout::new(max_width, max_height);
        if len < l.size {
            return Err(OpenError::TooSmall);
        }
        core::ptr::write_bytes(base, 0, HEADER_SIZE);
        let r = Region { base, len, last_seq: 0 };
        let h = r.header();
        h.version.store(VERSION, Relaxed);
        h.region_size.store(l.size as u64, Relaxed);
        h.max_width.store(max_width, Relaxed);
        h.max_height.store(max_height, Relaxed);
        h.buffers_offset.store(l.buffers_offset as u64, Relaxed);
        h.consumer_front.store(0, Relaxed);
        h.middle.store(1, Relaxed);
        h.producer_back.store(2, Relaxed);
        for (ring, off, cap) in [
            (&h.input, l.input_offset, INPUT_CAPACITY),
            (&h.to_producer, l.to_producer_offset, MSG_RING_BYTES),
            (&h.to_consumer, l.to_consumer_offset, MSG_RING_BYTES),
        ] {
            ring.offset.store(off as u64, Relaxed);
            ring.capacity.store(cap, Relaxed);
        }
        h.magic.store(MAGIC, Release);
        Ok(r)
    }

    /// Opens a region the other side laid out.
    ///
    /// # Safety
    /// As [`Region::init`].
    pub unsafe fn open(base: *mut u8, len: usize) -> Result<Region, OpenError> {
        if len < HEADER_SIZE {
            return Err(OpenError::TooSmall);
        }
        let r = Region { base, len, last_seq: 0 };
        let h = r.header();
        if h.magic.load(Acquire) != MAGIC {
            return Err(OpenError::BadMagic);
        }
        let v = h.version.load(Relaxed);
        if v != VERSION {
            return Err(OpenError::BadVersion(v));
        }
        let l = Layout::new(h.max_width.load(Relaxed), h.max_height.load(Relaxed));
        if len < l.size || h.region_size.load(Relaxed) as usize != l.size || h.buffers_offset.load(Relaxed) as usize != l.buffers_offset {
            return Err(OpenError::Corrupt);
        }
        Ok(r)
    }

    pub fn header(&self) -> &Header {
        // SAFETY: init/open checked the length; the header is all atomics.
        unsafe { &*(self.base as *const Header) }
    }

    pub fn layout(&self) -> Layout {
        let h = self.header();
        Layout::new(h.max_width.load(Relaxed), h.max_height.load(Relaxed))
    }

    pub fn stride(&self) -> usize {
        self.header().max_width.load(Relaxed) as usize * BPP
    }

    fn buffer_ptr(&self, index: u32) -> *mut u8 {
        let l = self.layout();
        debug_assert!(index < 3 && l.size <= self.len);
        // SAFETY: inside the region (checked on open).
        unsafe { self.base.add(l.buffers_offset + index as usize * l.buffer_size) }
    }

    // ---- producer --------------------------------------------------------------------------

    /// The buffer the producer paints next (stride [`Region::stride`]). It holds whatever was
    /// published two frames ago, so a producer painting only dirty areas must keep its own full
    /// copy and blit it, or repaint the full frame.
    pub fn back_buffer(&mut self) -> &mut [u8] {
        let i = self.header().producer_back.load(Relaxed);
        let size = self.layout().buffer_size;
        // SAFETY: the producer owns the back buffer until it publishes.
        unsafe { core::slice::from_raw_parts_mut(self.buffer_ptr(i), size) }
    }

    /// Hands the back buffer (with `width`x`height` content and the dirty rectangle) to the consumer.
    pub fn publish(&mut self, width: u32, height: u32, dirty: [u32; 4]) {
        let h = self.header();
        let back = h.producer_back.load(Relaxed);
        let slot = &h.slots[back as usize];
        let seq = h.publish_seq.load(Relaxed) + 1;
        slot.width.store(width.min(h.max_width.load(Relaxed)), Relaxed);
        slot.height.store(height.min(h.max_height.load(Relaxed)), Relaxed);
        for (d, v) in slot.dirty.iter().zip(dirty) {
            d.store(v, Relaxed);
        }
        slot.seq.store(seq, Relaxed);
        h.publish_seq.store(seq, Relaxed);
        let old = h.middle.swap(back | FRESH, AcqRel);
        h.producer_back.store(old & 3, Relaxed);
    }

    /// Next input event for the producer.
    pub fn pop_input(&self) -> Option<InputEvent> {
        let ring = &self.header().input;
        let tail = ring.tail.load(Relaxed);
        if tail == ring.head.load(Acquire) {
            return None;
        }
        let cap = ring.capacity.load(Relaxed);
        // SAFETY: offset/capacity set by init; the slot was written before head moved.
        let ev = unsafe { core::ptr::read_volatile(self.ring_ptr(ring).cast::<InputEvent>().add((tail % cap) as usize)) };
        ring.tail.store(tail.wrapping_add(1), Release);
        Some(ev)
    }

    /// Marks the producer alive (`now_ms`: any monotonic clock).
    pub fn producer_alive(&self, state: u32, pid: u32, now_ms: u64) {
        let h = self.header();
        h.producer_state.store(state, Relaxed);
        h.producer_pid.store(pid, Relaxed);
        h.producer_heartbeat_ms.store(now_ms, Release);
    }

    // ---- consumer --------------------------------------------------------------------------

    /// The newest published frame, if one arrived since the last call. Its pixels stay valid until
    /// the next call that returns `Some`.
    pub fn acquire(&mut self) -> Option<Frame> {
        let h = self.header();
        if h.middle.load(Acquire) & FRESH == 0 {
            return None;
        }
        let front = h.consumer_front.load(Relaxed);
        let got = h.middle.swap(front, AcqRel) & 3;
        h.consumer_front.store(got, Relaxed);
        let slot = &h.slots[got as usize];
        let (width, height, seq) = (slot.width.load(Relaxed), slot.height.load(Relaxed), slot.seq.load(Relaxed));
        let mut dirty = [0; 4];
        for (d, s) in dirty.iter_mut().zip(&slot.dirty) {
            *d = s.load(Relaxed);
        }
        if seq != self.last_seq + 1 {
            dirty = [0, 0, width, height];
        }
        self.last_seq = seq;
        Some(Frame { buffer: got, width, height, stride: self.stride(), dirty, seq })
    }

    /// Pixels of a frame from [`Region::acquire`].
    pub fn frame_pixels(&self, frame: &Frame) -> &[u8] {
        let len = frame.stride * frame.height as usize;
        // SAFETY: the consumer owns its front buffer until the next acquire.
        unsafe { core::slice::from_raw_parts(self.buffer_ptr(frame.buffer), len) }
    }

    /// Queues input for the producer; `false` when the ring is full (the event is dropped).
    pub fn push_input(&self, ev: InputEvent) -> bool {
        let ring = &self.header().input;
        let head = ring.head.load(Relaxed);
        let cap = ring.capacity.load(Relaxed);
        if head.wrapping_sub(ring.tail.load(Acquire)) >= cap {
            return false;
        }
        // SAFETY: the slot is free (between tail and head + cap).
        unsafe { core::ptr::write_volatile(self.ring_ptr(ring).cast::<InputEvent>().add((head % cap) as usize), ev) };
        ring.head.store(head.wrapping_add(1), Release);
        true
    }

    pub fn consumer_alive(&self, visible: bool, focused: bool, now_ms: u64) {
        let h = self.header();
        h.visible.store(visible as u32, Relaxed);
        h.focused.store(focused as u32, Relaxed);
        h.consumer_heartbeat_ms.store(now_ms, Release);
    }

    pub fn request_size(&self, width: u32, height: u32) {
        let h = self.header();
        h.requested_width.store(width, Relaxed);
        h.requested_height.store(height, Relaxed);
    }

    // ---- messages (both sides) ---------------------------------------------------------------

    /// Sends one message toward the other side (`from_producer` picks the ring). `false` if it
    /// doesn't fit now (or is larger than [`MAX_MESSAGE`]).
    pub fn send(&self, from_producer: bool, msg: &[u8]) -> bool {
        let ring = self.msg_ring(from_producer);
        if msg.len() > MAX_MESSAGE {
            return false;
        }
        let cap = ring.capacity.load(Relaxed);
        let need = 4 + align(msg.len(), 4) as u32;
        let head = ring.head.load(Relaxed);
        if cap - head.wrapping_sub(ring.tail.load(Acquire)) < need {
            return false;
        }
        let p = self.ring_ptr(ring);
        self.ring_write(p, cap, head, &(msg.len() as u32).to_le_bytes());
        self.ring_write(p, cap, head.wrapping_add(4), msg);
        ring.head.store(head.wrapping_add(need), Release);
        true
    }

    /// Receives the next message sent to this side into `out` (cleared first). `false` if none.
    #[cfg(feature = "std")]
    pub fn recv(&self, to_producer: bool, out: &mut std::vec::Vec<u8>) -> bool {
        out.clear();
        let mut buf = [0u8; MAX_MESSAGE];
        match self.recv_into(to_producer, &mut buf) {
            Some(n) => {
                out.extend_from_slice(&buf[..n]);
                true
            }
            None => false,
        }
    }

    /// Receives the next message into `buf`; its length, or `None` if there is none.
    pub fn recv_into(&self, to_producer: bool, buf: &mut [u8; MAX_MESSAGE]) -> Option<usize> {
        let ring = self.msg_ring(!to_producer);
        let tail = ring.tail.load(Relaxed);
        if tail == ring.head.load(Acquire) {
            return None;
        }
        let cap = ring.capacity.load(Relaxed);
        let p = self.ring_ptr(ring);
        let mut len = [0u8; 4];
        self.ring_read(p, cap, tail, &mut len);
        let len = (u32::from_le_bytes(len) as usize).min(MAX_MESSAGE);
        self.ring_read(p, cap, tail.wrapping_add(4), &mut buf[..len]);
        ring.tail.store(tail.wrapping_add(4 + align(len, 4) as u32), Release);
        Some(len)
    }

    fn msg_ring(&self, from_producer: bool) -> &Ring {
        let h = self.header();
        if from_producer {
            &h.to_consumer
        } else {
            &h.to_producer
        }
    }

    fn ring_ptr(&self, ring: &Ring) -> *mut u8 {
        // SAFETY: offsets set by init and checked against the length on open.
        unsafe { self.base.add(ring.offset.load(Relaxed) as usize) }
    }

    fn ring_write(&self, p: *mut u8, cap: u32, at: u32, bytes: &[u8]) {
        for (i, b) in bytes.iter().enumerate() {
            // SAFETY: index reduced mod capacity; the span is free per head/tail.
            unsafe { core::ptr::write_volatile(p.add((at.wrapping_add(i as u32) % cap) as usize), *b) };
        }
    }

    fn ring_read(&self, p: *mut u8, cap: u32, at: u32, out: &mut [u8]) {
        for (i, b) in out.iter_mut().enumerate() {
            // SAFETY: as ring_write; the span was published before head moved.
            *b = unsafe { core::ptr::read_volatile(p.add((at.wrapping_add(i as u32) % cap) as usize)) };
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;
    use alloc::{format, vec::Vec};
    use super::*;

    fn region(buf: &mut Vec<u64>) -> (Region, Region) {
        let l = Layout::new(8, 4);
        buf.resize(l.size / 8, 0);
        let p = buf.as_mut_ptr().cast::<u8>();
        unsafe { (Region::init(p, l.size, 8, 4).unwrap(), Region::open(p, l.size).unwrap()) }
    }

    #[test]
    fn frames_flow_newest_wins() {
        let mut mem = Vec::new();
        let (mut prod, mut cons) = region(&mut mem);
        assert!(cons.acquire().is_none());
        prod.back_buffer()[0] = 1;
        prod.publish(8, 4, [0, 0, 1, 1]);
        let f = cons.acquire().unwrap();
        assert_eq!((f.seq, f.dirty), (1, [0, 0, 1, 1]));
        assert_eq!(cons.frame_pixels(&f)[0], 1);
        assert!(cons.acquire().is_none());
        for v in 2..=4 {
            prod.back_buffer()[0] = v;
            prod.publish(8, 4, [0, 0, 1, 1]);
        }
        let f = cons.acquire().unwrap();
        assert_eq!((f.seq, f.dirty, cons.frame_pixels(&f)[0]), (4, [0, 0, 8, 4], 4));
    }

    /// The byte offsets PROTOCOL.md lists for producers in other languages.
    #[test]
    fn header_offsets_match_the_doc() {
        use core::mem::{offset_of, size_of};
        let fields = [
            offset_of!(Header, magic),
            offset_of!(Header, version),
            offset_of!(Header, region_size),
            offset_of!(Header, max_width),
            offset_of!(Header, max_height),
            offset_of!(Header, buffers_offset),
            offset_of!(Header, slots),
            offset_of!(Header, middle),
            offset_of!(Header, producer_back),
            offset_of!(Header, consumer_front),
            offset_of!(Header, producer_state),
            offset_of!(Header, producer_pid),
            offset_of!(Header, producer_heartbeat_ms),
            offset_of!(Header, consumer_heartbeat_ms),
            offset_of!(Header, requested_width),
            offset_of!(Header, requested_height),
            offset_of!(Header, visible),
            offset_of!(Header, focused),
            offset_of!(Header, publish_seq),
            offset_of!(Header, input),
            offset_of!(Header, to_producer),
            offset_of!(Header, to_consumer),
        ];
        assert_eq!(fields, [0, 4, 8, 16, 20, 24, 32, 128, 132, 136, 140, 144, 152, 160, 168, 172, 176, 180, 184, 192, 216, 240]);
        assert_eq!((size_of::<SlotMeta>(), offset_of!(SlotMeta, dirty), offset_of!(SlotMeta, seq)), (32, 8, 24));
        assert_eq!((size_of::<Ring>(), offset_of!(Ring, capacity), offset_of!(Ring, head), offset_of!(Ring, tail)), (24, 8, 12, 16));
        let l = Layout::new(360, 780);
        assert_eq!((l.input_offset, l.to_producer_offset, l.to_consumer_offset, l.buffers_offset), (4096, 36864, 299008, 561152));
    }

    #[test]
    fn input_and_messages() {
        let mut mem = Vec::new();
        let (prod, cons) = region(&mut mem);
        let ev = InputEvent { kind: kind::NAV, a: nav::SELECT, ..Default::default() };
        assert!(cons.push_input(ev));
        assert_eq!(prod.pop_input(), Some(ev));
        assert_eq!(prod.pop_input(), None);
        let mut buf = [0u8; MAX_MESSAGE];
        for i in 0..10_000u32 {
            let msg = format!("{{\"n\":{i}}}");
            assert!(prod.send(true, msg.as_bytes()));
            let n = cons.recv_into(false, &mut buf).unwrap();
            assert_eq!(&buf[..n], msg.as_bytes());
        }
        assert!(cons.send(false, b"hi"));
        assert_eq!(prod.recv_into(true, &mut buf), Some(2));
        assert!(prod.recv_into(true, &mut buf).is_none());
    }
}
