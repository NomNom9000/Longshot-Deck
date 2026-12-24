/// The class of guest memory `[addr, addr + len)` is wholly in (`region::*`), 0 when it is not wholly mapped.
#[must_use]
pub fn region(addr: u64, len: u64) -> i32 {
    // SAFETY: a value call.
    unsafe { crate::host::hos_mem_region(addr, len) }
}

/// [`region`]'s classes.
pub mod region {
    /// The game's image.
    pub const IMAGE: i32 = 1;
    /// Longshot's own objects.
    pub const SYSTEM: i32 = 2;
    /// The heap.
    pub const HEAP: i32 = 3;
    /// An address region the game mapped.
    pub const REGION: i32 = 4;
}

use core::ptr::NonNull;

/// The host address of guest address 0, and the window's end, as the host gave them (0: not asked yet).
#[cfg(not(feature = "fake"))]
static WINDOW_BASE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
#[cfg(not(feature = "fake"))]
static WINDOW_END: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The guest window's host base and end, asked of the host the first time (any thread; a race asks twice and gets
/// the same values, which never change in a run).
#[cfg(not(feature = "fake"))]
#[inline]
fn window() -> (usize, u64) {
    use core::sync::atomic::Ordering::{Acquire, Relaxed};
    // (acquire: the end is stored after the base with release, so an end seen means its base is seen; on x86 a plain load)
    let end = WINDOW_END.load(Acquire);
    if end != 0 {
        return (WINDOW_BASE.load(Relaxed), end);
    }
    window_slow()
}

#[cfg(not(feature = "fake"))]
#[cold]
fn window_slow() -> (usize, u64) {
    use core::sync::atomic::Ordering::{Relaxed, Release};
    // SAFETY: value calls. Guest address 0 is in the window (its end is past it), so its host address is the base:
    // hos.h's GP(0), whatever base the build has (a constant, or 0 on the web).
    let (end, base) = unsafe { (crate::ffi::hos_guest_end(), crate::ffi::hos_guest_bytes(0, 1) as usize) };
    // (the base first, the end after it with release: a reader that sees the end sees its base. Every thread that
    // races here stores the same two values)
    WINDOW_BASE.store(base, Relaxed);
    WINDOW_END.store(end, Release);
    (base, end)
}

/// The host pointer of the `len` bytes at guest `addr` in a window of host base `base` ending at guest address `end`:
/// `None` unless all of them are inside it (`hos_guest_range`'s test, host/hos.h).
#[inline]
#[must_use]
pub fn window_ptr(base: usize, end: u64, addr: u64, len: u64) -> Option<*mut u8> {
    (addr < end && len <= end - addr).then(|| base.wrapping_add(addr as usize) as *mut u8)
}

/// A host pointer to the `len` guest bytes at `addr`, or `None` when any of them is outside the guest window
/// (or the range wraps). The pointer is valid for the whole run: the window is mapped once and never moves.
///
/// Inline, with no call into the host: the window's base and end are asked of the host once (both are fixed for the
/// run) and the check is `hos_guest_range`'s (host/hos.h), so a guest read or write from Rust costs what the C's did.
#[must_use]
#[inline]
pub fn range(addr: u64, len: u64) -> Option<NonNull<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let (base, end) = window();
        NonNull::new(window_ptr(base, end, addr, len)?)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::range(addr, len)
    }
}

/// The guest bytes at `addr` copied into `out` without ever faulting: `false` when any of them is outside the guest
/// window or, on Windows, on a page with no memory behind it now (the heap is committed as the game touches it, and
/// pages it gives back are decommitted: a plain read would fault and commit the page). For reads of memory the game
/// may have let go of (the mod API's `memory.read`); `out` is left as it was or part filled when `false`.
#[must_use]
pub fn copy_out(addr: u64, out: &mut [u8]) -> bool {
    if out.is_empty() {
        return true;
    }
    // SAFETY: out is writable for its length; the host checks the guest range and copies through the kernel
    // on Windows, so no page fault is taken.
    unsafe { crate::host::hos_mem_copy_out(addr, out.as_mut_ptr().cast(), out.len() as u64) != 0 }
}

/// `size` bytes of guest memory from the system region (`hos_sys_alloc`), aligned to `align`, zeroed and never
/// freed: its guest address, or `None` when the region is full. For what lives as long as the run and the game
/// reads (a table the lifted code follows, strings an event reads after its request returns).
#[must_use]
pub fn sys_alloc(size: u64, align: u64) -> Option<u64> {
    // SAFETY: a value call; the host takes its own lock.
    let a = unsafe { crate::host::hos_sys_alloc(size, align) };
    (a != 0).then_some(a)
}

/// Frees memory the host's C allocated and handed to the game side (a data rule's table the C published).
///
/// # Safety
///
/// `p` must be null or come from the host's allocator, and must not be used again.
pub unsafe fn free_host(p: *mut core::ffi::c_void) {
    // SAFETY: the caller's contract.
    unsafe {
        crate::host::hos_free(p);
    }
}

/// Marks the pages of a range the game side wrote, as the lifted code's stores do, so the renderer's write
/// watch and the control bridge's watches see it.
pub fn mark(addr: u64, len: u64) {
    // (the host's size is 32 bits: a longer range in parts, each page marked once)
    const PART: u64 = 1 << 30;
    let mut at = addr;
    let mut left = len;
    while left > 0 {
        let n = left.min(PART);
        // SAFETY: stores into the host's mark table, one a page, for any address.
        unsafe { crate::host::hos_guest_mark(at, n as core::ffi::c_uint) };
        at = at.wrapping_add(n);
        left -= n;
    }
}

/// Before a write of more than a page: its pages marked now as well (`hos_writing`, host/hos.h). [`mark`] comes after the
/// whole of it, and until then the renderer's write-back of an evicted texture took the memory for its own. Never
/// instead of the mark after.
#[inline]
pub fn writing(addr: u64, len: u64) {
    if len > 4096 {
        mark(addr, len);
        // (no byte of the write seen before its mark)
        core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
    }
}

/// Sleeps while the aligned 32-bit guest word at `addr` holds `expected`, at most `ms` milliseconds (`None`: no
/// limit): `true` when woken or the word changed, `false` when the time ran out (or the system has no such wait, or
/// `addr` is no aligned word of the window). A wake may be spurious: read the word again.
pub fn wait32(addr: u64, expected: u32, ms: Option<u32>) -> bool {
    // SAFETY: a value call; the host checks the address and only reads the word.
    unsafe { crate::host::hos_guest_wait32(addr, expected, ms.unwrap_or(u32::MAX)) != 0 }
}

/// Wakes one thread sleeping in [`wait32`] on the guest word at `addr`, or every one (`all`).
pub fn wake32(addr: u64, all: bool) {
    // SAFETY: a value call; the host checks the address and does not write the word.
    unsafe {
        crate::host::hos_guest_wake32(addr, i32::from(all));
    }
}

#[cfg(test)]
mod tests {
    use super::window_ptr;

    #[test]
    fn the_inline_range_check_is_the_host_s() {
        let (base, end) = (0x1000_0000_0000usize, 0x80_0000_0000u64);
        assert_eq!(window_ptr(base, end, 0x8000_0000, 4), Some((base + 0x8000_0000) as *mut u8));
        assert_eq!(window_ptr(base, end, end - 4, 4), Some((base + end as usize - 4) as *mut u8), "its last bytes");
        assert_eq!(window_ptr(base, end, end - 4, 5), None, "past the end");
        assert_eq!(window_ptr(base, end, end, 0), None, "the end itself");
        assert_eq!(window_ptr(base, end, 8, u64::MAX), None, "a length that wraps");
        assert_eq!(window_ptr(base, end, u64::MAX, 1), None);
    }
}
