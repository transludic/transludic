mod dos;
mod exports;
mod file;
mod imports;
mod iter;
pub mod le;
pub mod pe;
mod relocations;
mod resources;

use anyhow::anyhow;
pub use dos::DOS;
pub use exports::*;
pub use imports::*;
pub use le::LE;
pub use pe::PE;
pub use relocations::*;
pub use resources::*;

/// Read a C-style nul terminated string from a buffer.
/// Various PE structures use these, sometimes with an optional nul.
pub(crate) fn c_str(buf: &[u8]) -> &[u8] {
    let len = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    &buf[..len]
}

/// The entries of an x64 exception directory (.pdata): one per non-leaf function.
pub fn runtime_functions(dir: &[u8]) -> Vec<file::RUNTIME_FUNCTION> {
    iter::iter_pod::<file::RUNTIME_FUNCTION>(dir).collect()
}

pub enum Parse {
    PE(PE),
    /// A 32-bit LE image behind an MZ stub (DOS/4GW and other DOS extenders).
    LE(LE),
    DOS(DOS),
}

pub fn parse(buf: &[u8]) -> anyhow::Result<Parse> {
    let dos = DOS::parse(buf).map_err(|err| anyhow!("reading DOS header: {}", err))?;

    let pe_offset = dos.header.new_header_ofs as usize;
    if pe_offset < buf.len() && pe::has_pe_signature(&buf[pe_offset..]) {
        let pe = PE::parse(&buf[pe_offset..])?;
        Ok(Parse::PE(pe))
    } else if le::find(buf).is_some() {
        Ok(Parse::LE(LE::parse(buf)?))
    } else {
        Ok(Parse::DOS(dos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::IMAGE_SECTION_HEADER;

    #[test]
    fn kkrunchy_header() {
        let mut header = IMAGE_SECTION_HEADER::default();
        header.Name = *b"kkrunchy";
        assert_eq!(header.name().unwrap(), "kkrunchy");
    }

    use std::io::Write;

    #[test]
    fn dos_header() {
        let mut buf: Vec<u8> = Vec::new();
        buf.write_all(b"MZ").unwrap();
        buf.write_all(&[0; 0x3a]).unwrap();
        buf.write_all(&0xFFFFFFFFu32.to_le_bytes()).unwrap();
        assert!(parse(&buf).is_ok()); // no crash
    }
}
