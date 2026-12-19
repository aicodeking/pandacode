//! Bounded live message tail. Full pages never change. One append-only page
//! coalesces small writes. The head cursor may point into either kind of page.
use std::collections::VecDeque;

pub const PAGE_BYTES: usize = 16 * 1024;

#[derive(Default)]
struct Page {
    text: String,
    units: usize,
}

pub struct StreamPageDeque {
    pages: VecDeque<Page>,
    max_bytes: usize,
    head: usize,
    bytes: usize,
    units: usize,
    byte_end: usize,
    unit_end: usize,
}

#[derive(Debug)]
pub struct PageView<'a> {
    pub text: &'a str,
    pub byte_offset: usize,
    pub utf16_offset: usize,
    pub utf16_len: usize,
}

impl Default for StreamPageDeque {
    fn default() -> Self {
        Self::new(super::state_machine::LIVETAIL_MAX_BYTES)
    }
}

impl StreamPageDeque {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            pages: VecDeque::new(),
            max_bytes,
            head: 0,
            bytes: 0,
            units: 0,
            byte_end: 0,
            unit_end: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.bytes
    }
    pub fn is_empty(&self) -> bool {
        self.bytes == 0
    }
    pub fn utf16_len(&self) -> usize {
        self.units
    }
    pub fn utf16_end(&self) -> usize {
        self.unit_end
    }
    pub fn utf16_offset(&self) -> usize {
        self.unit_end - self.units
    }
    pub fn byte_offset(&self) -> usize {
        self.byte_end - self.bytes
    }

    /// Start another message, resetting the absolute cursors.
    pub fn clear(&mut self) {
        *self = Self::new(self.max_bytes);
    }

    /// Returns the message-relative UTF-16 cursor before this delta.
    pub fn append(&mut self, mut delta: &str) -> usize {
        let start = self.unit_end;
        // An oversized write must never allocate pages for the discarded prefix.
        if delta.len() > self.max_bytes {
            let split = delta.ceil_char_boundary(delta.len() - self.max_bytes);
            self.pages.clear();
            self.head = 0;
            self.bytes = 0;
            self.units = 0;
            self.byte_end += split;
            self.unit_end += utf16_len_simd(&delta.as_bytes()[..split]);
            delta = &delta[split..];
        }
        while !delta.is_empty() {
            let room = self.pages.back().map_or(0, |p| PAGE_BYTES - p.text.len());
            let mut size = delta.floor_char_boundary(room.min(delta.len()));
            if size == 0 {
                self.pages.push_back(Page {
                    text: String::with_capacity(PAGE_BYTES),
                    units: 0,
                });
                size = delta.floor_char_boundary(PAGE_BYTES.min(delta.len()));
            }
            let piece = &delta[..size];
            let units = utf16_len_simd(piece.as_bytes());
            let tail = self.pages.back_mut().unwrap();
            tail.text.push_str(piece);
            tail.units += units;
            self.bytes += size;
            self.units += units;
            self.byte_end += size;
            self.unit_end += units;
            delta = &delta[size..];
        }
        self.evict();
        start
    }

    fn evict(&mut self) {
        while self.bytes > self.max_bytes {
            let first = self.pages.front_mut().unwrap();
            let live = &first.text[self.head..];
            let cut = live.ceil_char_boundary((self.bytes - self.max_bytes).min(live.len()));
            self.bytes -= cut;
            if cut == live.len() {
                self.units -= first.units;
                self.head = 0;
                self.pages.pop_front();
            } else {
                // Only scan the discarded fragment. No compaction or rescanning the tail.
                let units = utf16_len_simd(&live.as_bytes()[..cut]);
                self.head += cut;
                self.units -= units;
                first.units -= units;
            }
        }
    }

    pub fn snapshot(&self) -> impl Iterator<Item = PageView<'_>> {
        let mut byte_offset = self.byte_offset();
        let mut utf16_offset = self.utf16_offset();
        self.pages.iter().enumerate().map(move |(i, p)| {
            let text = &p.text[if i == 0 { self.head } else { 0 }..];
            let view = PageView {
                text,
                byte_offset,
                utf16_offset,
                utf16_len: p.units,
            };
            byte_offset += text.len();
            utf16_offset += p.units;
            view
        })
    }

    /// Flatten at most max_bytes, returning the newest whole scalars.
    pub fn flatten(&self, max_bytes: usize) -> String {
        let mut skip = self.bytes.saturating_sub(max_bytes);
        let mut out = String::with_capacity(self.bytes - skip);
        for page in self.snapshot() {
            if skip >= page.text.len() {
                skip -= page.text.len();
                continue;
            }
            out.push_str(&page.text[page.text.ceil_char_boundary(skip)..]);
            skip = 0;
        }
        out
    }
}

// Each non-continuation contributes one unit and each 1111xxxx lead one
// more. This is additive even across arbitrary vector and page boundaries.
// These helpers count byte classes, and do not validate UTF-8.
fn swar_units(bytes: &[u8]) -> usize {
    const HIGH: u64 = 0x8080808080808080;
    let (words, rest) = bytes.as_chunks::<8>();
    let mut count = bytes.len();
    for word in words {
        let v = u64::from_le_bytes(*word);
        count -= ((v & !(v << 1)) & HIGH).count_ones() as usize;
        count += ((v & (v << 1) & (v << 2) & (v << 3)) & HIGH).count_ones() as usize;
    }
    for &b in rest {
        count -= usize::from(b & 0xc0 == 0x80);
        count += usize::from(b >= 0xf0);
    }
    count
}

fn swar_lines(bytes: &[u8], base: usize, lines: &mut Vec<usize>) {
    const LOW: u64 = 0x7f7f7f7f7f7f7f7f;
    let (words, rest) = bytes.as_chunks::<8>();
    for (i, word) in words.iter().enumerate() {
        let v = u64::from_le_bytes(*word) ^ 0x0a0a0a0a0a0a0a0a;
        // Exact zero mask: clearing high bits prevents carries across lanes.
        let mut mask = !(((v & LOW) + LOW) | v | LOW);
        while mask != 0 {
            lines.push(base + i * 8 + mask.trailing_zeros() as usize / 8);
            mask &= mask - 1;
        }
    }
    for (i, &b) in rest.iter().enumerate() {
        if b == b'\n' {
            lines.push(base + words.len() * 8 + i);
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod neon {
    use std::arch::aarch64::*;
    #[target_feature(enable = "neon")]
    pub(super) fn units(bytes: &[u8]) -> usize {
        let (chunks, rest) = bytes.as_chunks::<16>();
        let mut n = 0;
        for chunk in chunks {
            // SAFETY: exact 16-byte slice, unaligned loads supported.
            let v = unsafe { vld1q_u8(chunk.as_ptr()) };
            let continuation = vceqq_u8(vandq_u8(v, vdupq_n_u8(0xc0)), vdupq_n_u8(0x80));
            let extra = vcgeq_u8(v, vdupq_n_u8(0xf0));
            let counts = vsubq_u8(vaddq_u8(vdupq_n_u8(1), continuation), extra);
            n += vaddvq_u8(counts) as usize;
        }
        n + super::swar_units(rest)
    }
    #[target_feature(enable = "neon")]
    pub(super) fn lines(bytes: &[u8], out: &mut Vec<usize>) {
        let (chunks, rest) = bytes.as_chunks::<16>();
        for (i, chunk) in chunks.iter().enumerate() {
            // SAFETY: exact 16-byte slice, unaligned loads supported.
            let v = unsafe { vld1q_u8(chunk.as_ptr()) };
            let matches = vceqq_u8(v, vdupq_n_u8(b'\n'));
            if vmaxvq_u8(matches) != 0 {
                // Compress pairs of lanes into two four-bit masks per byte.
                let packed = vshrn_n_u16::<4>(vreinterpretq_u16_u8(matches));
                let mut mask = u64::from_le(vget_lane_u64::<0>(vreinterpret_u64_u8(packed)))
                    & 0x1111111111111111;
                while mask != 0 {
                    out.push(i * 16 + mask.trailing_zeros() as usize / 4);
                    mask &= mask - 1;
                }
            }
        }
        super::swar_lines(rest, chunks.len() * 16, out);
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::*;
    #[target_feature(enable = "avx2")]
    pub(super) fn units(bytes: &[u8]) -> usize {
        let (chunks, rest) = bytes.as_chunks::<32>();
        let mut n = 0;
        for chunk in chunks {
            // SAFETY: exact 32-byte slice and loadu does not require alignment.
            let v = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
            let cont = _mm256_cmpeq_epi8(
                _mm256_and_si256(v, _mm256_set1_epi8(-64)),
                _mm256_set1_epi8(-128),
            );
            let extra = _mm256_cmpeq_epi8(
                _mm256_and_si256(v, _mm256_set1_epi8(-16)),
                _mm256_set1_epi8(-16),
            );
            n += 32 - _mm256_movemask_epi8(cont).count_ones() as usize
                + _mm256_movemask_epi8(extra).count_ones() as usize;
        }
        n + super::swar_units(rest)
    }
    #[target_feature(enable = "avx2")]
    pub(super) fn lines(bytes: &[u8], out: &mut Vec<usize>) {
        let (chunks, rest) = bytes.as_chunks::<32>();
        for (i, chunk) in chunks.iter().enumerate() {
            // SAFETY: exact 32-byte slice and loadu does not require alignment.
            let v = unsafe { _mm256_loadu_si256(chunk.as_ptr().cast()) };
            let mut mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, _mm256_set1_epi8(10))) as u32;
            while mask != 0 {
                out.push(i * 32 + mask.trailing_zeros() as usize);
                mask &= mask - 1;
            }
        }
        super::swar_lines(rest, chunks.len() * 32, out);
    }
}

/// Number of UTF-16 code units in UTF-8 input. Not a validity check.
pub fn utf16_len_simd(bytes: &[u8]) -> usize {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        // SAFETY: runtime feature checked above.
        return unsafe { neon::units(bytes) };
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: runtime feature checked above.
        return unsafe { avx2::units(bytes) };
    }
    swar_units(bytes)
}

/// Byte indices of all LF delimiters. A trailing partial record is left open.
pub fn scan_ndjson_lines_simd(bytes: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        // SAFETY: runtime feature checked above.
        unsafe { neon::lines(bytes, &mut out) };
        return out;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: runtime feature checked above.
        unsafe { avx2::lines(bytes, &mut out) };
        return out;
    }
    swar_lines(bytes, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(s: &str) {
        let expected = s.encode_utf16().count();
        assert_eq!(utf16_len_simd(s.as_bytes()), expected);
        assert_eq!(swar_units(s.as_bytes()), expected);
        let indices = s.match_indices('\n').map(|(i, _)| i).collect::<Vec<_>>();
        let mut portable = Vec::new();
        swar_lines(s.as_bytes(), 0, &mut portable);
        assert_eq!(portable, indices);
        assert_eq!(scan_ndjson_lines_simd(s.as_bytes()), indices);
    }

    #[test]
    fn scanners_match_scalar_at_every_lane_and_remainder() {
        for padding in 0..64 {
            for tail in 0..32 {
                check(&format!(
                    "{}\n\u{7f}\u{80}é\u{7ff}\u{800}🌎\n\n界\u{ffff}\u{10000}\u{10ffff}\r\n{}",
                    "a".repeat(padding),
                    "\n".repeat(tail)
                ));
            }
        }
        let all: String = (0..=0x10ffff).filter_map(char::from_u32).collect();
        check(&all);
    }

    fn kernel_cases() -> Vec<String> {
        let edge = "\n\u{7f}\u{80}é\u{7ff}\u{800}🌎\n\n界\u{ffff}\u{10000}\u{10ffff}\r\n";
        (0..70)
            .flat_map(|pad| {
                [
                    format!("{}{edge}", "a".repeat(pad)),
                    format!("{}{}", "🌎".repeat(pad), "\n".repeat(pad % 33)),
                    format!("{}{edge}{}", "\n".repeat(pad), "é".repeat(pad)),
                ]
            })
            .chain(["".into(), "\n".repeat(64), "界".repeat(40)])
            .collect()
    }

    fn scalar_lines(s: &str) -> Vec<usize> {
        s.match_indices('\n').map(|(i, _)| i).collect()
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_kernels_match_scalar_reference() {
        for s in kernel_cases() {
            // SAFETY: NEON is a baseline feature of every aarch64 Rust target.
            assert_eq!(unsafe { neon::units(s.as_bytes()) }, s.encode_utf16().count(), "{s:?}");
            let mut out = Vec::new();
            // SAFETY: as above.
            unsafe { neon::lines(s.as_bytes(), &mut out) };
            assert_eq!(out, scalar_lines(&s), "{s:?}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_kernels_match_scalar_reference() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            eprintln!("skipping AVX2 parity check: CPU does not support AVX2");
            return;
        }
        for s in kernel_cases() {
            // SAFETY: AVX2 detected above.
            assert_eq!(unsafe { avx2::units(s.as_bytes()) }, s.encode_utf16().count(), "{s:?}");
            let mut out = Vec::new();
            // SAFETY: as above.
            unsafe { avx2::lines(s.as_bytes(), &mut out) };
            assert_eq!(out, scalar_lines(&s), "{s:?}");
        }
    }

    #[test]
    fn tail_matches_scalar_suffix_and_offsets() {
        for limit in [
            0,
            1,
            3,
            11,
            PAGE_BYTES - 1,
            PAGE_BYTES,
            PAGE_BYTES + 7,
            2 * PAGE_BYTES + 1,
        ] {
            let mut deque = StreamPageDeque::new(limit);
            let mut reference = String::new();
            for part in [
                "a".repeat(PAGE_BYTES - 2),
                "😀".repeat(20),
                "😃é".into(),
                "界".repeat(PAGE_BYTES * 2),
                "b".repeat(PAGE_BYTES),
                "".into(),
            ] {
                assert_eq!(deque.append(&part), reference.encode_utf16().count());
                reference.push_str(&part);
                let begin = reference.ceil_char_boundary(reference.len().saturating_sub(limit));
                let expected = &reference[begin..];
                assert_eq!(deque.len(), expected.len());
                assert_eq!(deque.is_empty(), expected.is_empty());
                assert_eq!(deque.utf16_len(), expected.encode_utf16().count());
                assert_eq!(deque.utf16_end(), reference.encode_utf16().count());
                assert_eq!(deque.flatten(limit), expected);
                assert_eq!(
                    deque.flatten(7),
                    &expected[expected.ceil_char_boundary(expected.len().saturating_sub(7))..]
                );
                let mut pos = begin;
                for view in deque.snapshot() {
                    assert!(view.text.len() <= PAGE_BYTES);
                    assert_eq!(view.byte_offset, pos);
                    assert_eq!(view.utf16_offset, reference[..pos].encode_utf16().count());
                    assert_eq!(view.utf16_len, view.text.encode_utf16().count());
                    pos += view.text.len();
                }
                assert_eq!(pos, reference.len());
            }
            deque.clear();
            assert_eq!(deque.append("x"), 0);
        }
    }

    #[test]
    fn small_appends_share_pages_and_never_move_the_live_prefix() {
        let mut pages = StreamPageDeque::default();
        let delta = "a".repeat(64);
        for _ in 0..8192 {
            pages.append(&delta);
        }
        assert_eq!(pages.snapshot().count(), 32);
        let address = pages.snapshot().next().unwrap().text.as_ptr();
        pages.append(&delta);
        assert_eq!(
            pages.snapshot().next().unwrap().text.as_ptr(),
            address.wrapping_add(64)
        );
        assert_eq!(pages.byte_offset(), 64);
    }
}
