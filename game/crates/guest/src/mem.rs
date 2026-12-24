//! Guest memory as bytes: copies in and out, and texts.

use crate::{GuestError, checked};

/// Copies `out.len()` guest bytes at `addr` into `out`.
pub fn read_bytes(addr: u64, out: &mut [u8]) -> Result<(), GuestError> {
    if out.is_empty() {
        return Ok(());
    }
    let p = checked(addr, out.len() as u64, 1)?;
    for (i, b) in out.iter_mut().enumerate() {
        // SAFETY: checked() returned a host pointer to out.len() mapped bytes; i is below that. Volatile, one byte
        // at a time, because the lifted code may write these bytes while they are copied.
        *b = unsafe { core::ptr::read_volatile(p.as_ptr().add(i)) };
    }
    Ok(())
}

/// Copies `bytes` into guest memory at `addr`, and marks the pages written.
pub fn write_bytes(addr: u64, bytes: &[u8]) -> Result<(), GuestError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let p = checked(addr, bytes.len() as u64, 1)?;
    host_sys::mem::writing(addr, bytes.len() as u64);
    for (i, b) in bytes.iter().enumerate() {
        // SAFETY: as in read_bytes, for writing.
        unsafe { core::ptr::write_volatile(p.as_ptr().add(i), *b) };
    }
    host_sys::mem::mark(addr, bytes.len() as u64);
    Ok(())
}

/// The NUL-terminated text at `addr`, at most `max` bytes before its NUL, without the NUL. The bytes as they are
/// (the game's texts are UTF-8, but nothing here checks it).
pub fn read_cstr(addr: u64, max: usize) -> Result<Vec<u8>, GuestError> {
    let mut out = Vec::new();
    let mut at = addr;
    // (a page at a time, so a text that ends just before an unmapped page is still read)
    while out.len() < max {
        let page_left = 0x1000 - (at & 0xfff);
        let n = page_left.min((max - out.len()) as u64);
        let mut buf = vec![0u8; n as usize];
        read_bytes(at, &mut buf)?;
        if let Some(end) = buf.iter().position(|&b| b == 0) {
            out.extend_from_slice(&buf[..end]);
            return Ok(out);
        }
        out.extend_from_slice(&buf);
        at += n;
    }
    Err(GuestError::Unterminated { addr, max })
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn copies_bytes_both_ways() {
        fake::reset();
        fake::map(0x9000_0000, 0x20);
        write_bytes(0x9000_0004, b"abc").unwrap();
        let mut out = [0u8; 3];
        read_bytes(0x9000_0004, &mut out).unwrap();
        assert_eq!(&out, b"abc");
        assert_eq!(fake::marks(), [(0x9000_0004, 3)]);
        assert!(read_bytes(0x9000_001e, &mut [0u8; 4]).is_err());
    }

    #[test]
    fn marks_a_write_of_more_than_a_page_before_it_too() {
        fake::reset();
        fake::map(0x9000_0000, 0x4000);
        write_bytes(0x9000_0000, &[1; 4096]).unwrap();
        assert_eq!(fake::marks(), [(0x9000_0000, 4096)]);
        write_bytes(0x9000_1000, &[2; 4097]).unwrap();
        assert_eq!(fake::marks()[1..], [(0x9000_1000, 4097); 2]);
        assert_eq!(fake::held_at_marks()[1..], [[0; 4097], [2; 4097]], "once before the write, once after");
    }

    #[test]
    fn reads_a_text_to_its_nul_across_pages() {
        fake::reset();
        fake::map(0x9000_0000, 0x2000);
        fake::write(0x9000_0ffe, b"hello\0");
        assert_eq!(read_cstr(0x9000_0ffe, 64).unwrap(), b"hello");
        assert!(matches!(read_cstr(0x9000_0ffe, 3), Err(GuestError::Unterminated { .. })));
    }

    #[test]
    fn a_text_at_the_window_end_with_no_nul_is_refused() {
        fake::reset();
        fake::map(0x9000_0000, 0x1000);
        fake::write(0x9000_0ffc, b"abcd");
        assert!(matches!(read_cstr(0x9000_0ffc, 64), Err(GuestError::Unmapped { .. })));
    }
}
