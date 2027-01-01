//! Standalone parity test adapter. Not a runtime endpoint or packaged binary.
#[path = "../src/unicode.rs"]
mod unicode;
use std::io::{self, Read, Write};

fn main() -> io::Result<()> {
    assert_eq!(unicode::UNICODE_VERSION, "16.0.0");
    let mut input = io::stdin().lock();
    let mut output = io::BufWriter::new(io::stdout().lock());
    loop {
        let mut mode = [0u8; 1];
        if input.read(&mut mode)? == 0 {
            break;
        }
        let mut length = [0u8; 4];
        input.read_exact(&mut length)?;
        let size = u32::from_le_bytes(length) as usize;
        if size > 65536 {
            return Err(io::Error::other("Oversized parity frame"));
        }
        let mut data = vec![0; size];
        input.read_exact(&mut data)?;
        let value = match mode[0] {
            0 => unicode::casefold_bytes(&data),
            1 => unicode::nfc_casefold_bytes(&data),
            2 => unicode::nfc(std::str::from_utf8(&data).map_err(io::Error::other)?).into_bytes(),
            _ => return Err(io::Error::other("Invalid parity mode")),
        };
        output.write_all(&u32::try_from(value.len()).unwrap().to_le_bytes())?;
        output.write_all(&value)?;
    }
    output.flush()
}
