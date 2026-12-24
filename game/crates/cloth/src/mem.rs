//! Guest memory as the kernels take it: host pointers of whole guest ranges, checked once a call.
//!
//! The kernels read and write through host pointers into the host's window over the guest's memory (mapped once, never
//! moved). A hook resolves every range a kernel may touch before it runs it (`host`, or `span` for a range the hook
//! reads itself): a range not wholly in the window is a decline. Guest values are read unaligned, little-endian, as the
//! game stores them. Every store a kernel makes is marked for the renderer's write watch (`mark`), as the lifted stores
//! are.

/// The host pointer of the guest bytes `[a, a + n)`, `None` when any is outside the guest window or the range wraps.
pub(crate) fn host(a: u64, n: u64) -> Option<*mut u8> {
    host_sys::mem::range(a, n).map(core::ptr::NonNull::as_ptr)
}

/// The guest bytes `[a, a + n)` as a [`Span`], `None` when any is outside the guest window, the range wraps or `n` is
/// over `usize`.
#[inline]
pub(crate) fn span(a: u64, n: u64) -> Option<Span> {
    let len = usize::try_from(n).ok()?;
    host(a, n).map(|p| Span { p, len })
}

/// A resolved guest range: its host pointer and its length. Its loads are safe: each is checked against the length,
/// and the range stays readable for the process (the window is mapped once and never moved).
#[derive(Clone, Copy)]
pub(crate) struct Span {
    p: *mut u8,
    len: usize,
}

impl Span {
    /// The host pointer, for a kernel or a copy that takes the whole range.
    #[inline(always)]
    pub fn ptr(self) -> *mut u8 {
        self.p
    }

    /// The host pointer of `[off, off + n)`, checked inside the span.
    #[inline(always)]
    fn at(self, off: usize, n: usize) -> *const u8 {
        assert!(off <= self.len && n <= self.len - off, "cloth: a load outside its resolved range");
        // SAFETY: off <= len: inside (or one past) the range `span` resolved.
        unsafe { self.p.add(off) }
    }

    /// The byte at `off`.
    #[inline(always)]
    pub fn ld8(self, off: usize) -> u32 {
        // SAFETY: `at` checked the byte inside the span, which `span` resolved readable.
        u32::from(unsafe { self.at(off, 1).read() })
    }

    /// The u32 at `off`.
    #[inline(always)]
    pub fn ld32(self, off: usize) -> u32 {
        // SAFETY: as `ld8`, for 4 bytes.
        unsafe { self.at(off, 4).cast::<u32>().read_unaligned() }
    }

    /// The u64 at `off`.
    #[inline(always)]
    pub fn ld64(self, off: usize) -> u64 {
        // SAFETY: as `ld8`, for 8 bytes.
        unsafe { self.at(off, 8).cast::<u64>().read_unaligned() }
    }

    /// The u16 at `off`, unchecked: for the scans below, which check their whole range once.
    ///
    /// # Safety
    ///
    /// `off + 2 <= len`.
    #[inline(always)]
    unsafe fn ld16_unchecked(self, off: usize) -> u32 {
        // SAFETY: the caller's: inside the span, which `span` resolved readable.
        u32::from(unsafe { self.p.add(off).cast::<u16>().read_unaligned() })
    }

    /// The `count` u16 at `off`, `off + stride`, ..., in order. The range is checked once, not per load.
    #[inline(always)]
    pub fn u16s(self, off: usize, count: usize, stride: usize) -> impl Iterator<Item = u32> {
        let fits = count == 0
            || (count - 1)
                .checked_mul(stride)
                .and_then(|e| e.checked_add(off))
                .and_then(|e| e.checked_add(2))
                .is_some_and(|e| e <= self.len);
        assert!(fits, "cloth: a scan outside its resolved range");
        // SAFETY: checked above: off + i * stride + 2 <= len for every i < count.
        (0..count).map(move |i| unsafe { self.ld16_unchecked(off + i * stride) })
    }

    /// For each of `starts` in order, the `count` consecutive u16 from byte `start - base` (a run of the span), every
    /// start inside `[base, top]`; checked once (`top - base + 2 count <= len`), not per load. (A start outside is
    /// clamped to it, so a guest that changed the starts under the scan cannot make it read outside the span.)
    #[inline(always)]
    pub fn u16_runs(
        self,
        starts: impl Iterator<Item = u32>,
        base: u32,
        top: u32,
        count: usize,
    ) -> impl Iterator<Item = u32> {
        let last = top.checked_sub(base).map(|t| t as usize);
        let fits =
            last.is_some_and(|t| count.checked_mul(2).and_then(|c| c.checked_add(t)).is_some_and(|e| e <= self.len));
        assert!(fits, "cloth: runs outside their resolved range");
        let last = last.unwrap_or(0);
        starts.flat_map(move |s| {
            let at = (s.wrapping_sub(base) as usize).min(last);
            // SAFETY: checked above: at + 2 j + 2 <= last + 2 count <= len for every j < count.
            (0..count).map(move |j| unsafe { self.ld16_unchecked(at + 2 * j) })
        })
    }

    /// The four u32 lanes at `off`.
    #[inline(always)]
    pub fn ld128(self, off: usize) -> [u32; 4] {
        let p = self.at(off, 16);
        // SAFETY: as `ld8`: `at` checked all 16 bytes.
        core::array::from_fn(|i| unsafe { p.add(4 * i).cast::<u32>().read_unaligned() })
    }
}

/// Whether `[a, a + an)` and `[b, b + bn)` meet.
pub(crate) fn overlaps(a: u64, an: u64, b: u64, bn: u64) -> bool {
    a < b.wrapping_add(bn) && b < a.wrapping_add(an)
}

/// [`mark`] before the write too, when it is more than a page (`host_sys::mem::writing`): for an output of its own, which the
/// game may just have been given. The particles moved in place are memory it uses already.
pub(crate) fn writing(a: u64, n: u64) {
    host_sys::mem::writing(a, n);
}

/// The guest range `[a, a + n)` marked written.
pub(crate) fn mark(a: u64, n: u64) {
    host_sys::mem::mark(a, n);
}

/// The lowest and the highest u16 at the offsets `at` of records `[from, n)` of `size` bytes in `rec` (`(0xffff, 0)`
/// for none). The bounds are checked once for the records, not per load.
pub(crate) fn u16_span(rec: Span, from: u64, n: u64, size: u64, at: &[u64]) -> (u32, u32) {
    record_u16s(rec, from, n, size, at).fold((0xffff, 0), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// The u16 at the offsets `at` of records `[from, n)` of `size` bytes in `rec`, record by record and each in the order
/// of `at`. The bounds are checked once for the records, not per load.
#[inline(always)]
pub(crate) fn record_u16s(rec: Span, from: u64, n: u64, size: u64, at: &[u64]) -> impl Iterator<Item = u32> + '_ {
    let fits = from >= n
        || (n.checked_mul(size).is_some_and(|e| e <= rec.len as u64)
            && at.iter().all(|&o| o.checked_add(2).is_some_and(|e| e <= size)));
    assert!(fits, "cloth: records outside their resolved range");
    (from..n).flat_map(move |i| {
        // SAFETY: checked above (or no record): i * size + o + 2 <= n * size <= len, inside the span.
        at.iter().map(move |&o| unsafe { rec.ld16_unchecked((i * size + o) as usize) })
    })
}

/// The highest u16 at the offsets `at` of records `[0, n)` (0 for none).
pub(crate) fn top_u16(rec: Span, n: u64, size: u64, at: &[u64]) -> u32 {
    u16_span(rec, 0, n, size, at).1
}

/// The offsets of the 16 u16 indices of a collision batch.
pub(crate) const BATCH_AT: [u64; 16] = [0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30];

/// Records naming particle slots: `n` of `size` bytes in `p`, each slot a u16 at the offsets `at`.
pub(crate) struct Records<'a> {
    pub p: Span,
    pub n: u64,
    pub size: u64,
    pub at: &'a [u64],
}

impl Records<'_> {
    /// The highest slot they name (0 for none).
    pub fn top(&self) -> u32 {
        top_u16(self.p, self.n, self.size, self.at)
    }

    /// Every slot they name, record by record (checked once, as [`record_u16s`]).
    pub fn slots(&self) -> impl Iterator<Item = u32> + '_ {
        record_u16s(self.p, 0, self.n, self.size, self.at)
    }
}
