//! Shared ELF64 validation for offline guest packaging and release bundles.
//! Source-stage fixtures historically need no executable type. Release
//! artifacts must additionally be ET_EXEC or ET_DYN.
use std::ffi::{c_char, CStr};

const MAX_GUEST: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    GuestPackage,
    GuestRelease,
    HostRelease,
}

pub fn validate(data: &[u8], machine: u16, role: Role) -> Result<(), &'static CStr> {
    if data.len() < 64
        || role == Role::GuestPackage && data.len() > MAX_GUEST
        || !data.starts_with(b"\x7fELF\x02\x01")
    {
        return Err(c"Invalid guest ELF");
    }
    let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    if word(18) != machine {
        return Err(c"Wrong guest ELF architecture");
    }
    let invalid = c"Invalid guest ELF headers";
    if role != Role::GuestPackage && !matches!(word(16), 2 | 3) {
        return Err(invalid);
    }
    let offset = usize::try_from(u64::from_le_bytes(data[32..40].try_into().unwrap()))
        .map_err(|_| invalid)?;
    let stride = usize::from(word(54));
    let count = usize::from(word(56));
    if stride < 56 || !(1..=128).contains(&count) {
        return Err(invalid);
    }
    let table = data.get(offset..)
        .and_then(|tail| tail.get(..stride * count))
        .ok_or(invalid)?;
    if role != Role::HostRelease
        && table.chunks_exact(stride).any(|entry| entry[..4] == 3u32.to_le_bytes())
    {
        return Err(c"Guest ELF needs a dynamic linker");
    }
    Ok(())
}

/// # Safety
/// Caller provides a readable buffer of len bytes for this call.
/// The returned error string has static lifetime. Null means success.
#[no_mangle]
pub unsafe extern "C" fn lyra_guest_elf(data: *const u8, len: usize, machine: u16) -> *const c_char {
    if data.is_null() || len > MAX_GUEST || !matches!(machine, 183 | 62) {
        return c"Invalid guest ELF".as_ptr();
    }
    let raw = std::slice::from_raw_parts(data, len);
    match validate(raw, machine, Role::GuestPackage) {
        Ok(()) => std::ptr::null(),
        Err(error) => error.as_ptr(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_type_and_interpreter_are_independent() {
        let mut data = [0; 176];
        data[..6].copy_from_slice(b"\x7fELF\x02\x01");
        data[18] = 183;
        data[32] = 64;
        data[54] = 56;
        data[56] = 2;
        assert!(validate(&data, 183, Role::GuestPackage).is_ok());
        assert!(validate(&data, 183, Role::GuestRelease).is_err());
        data[16] = 3;
        assert!(validate(&data, 183, Role::GuestRelease).is_ok());
        assert!(validate(&data[..175], 183, Role::GuestPackage).is_err());
        data[120] = 3;
        assert!(validate(&data, 183, Role::GuestPackage).is_err());
        assert!(validate(&data, 183, Role::GuestRelease).is_err());
        assert!(validate(&data, 183, Role::HostRelease).is_ok());
        data[32..40].fill(255);
        assert!(validate(&data, 183, Role::HostRelease).is_err());
    }
}
