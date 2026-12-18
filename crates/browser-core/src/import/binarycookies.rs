//! Parser for Apple's `Cookies.binarycookies` format (Safari and WebKit apps).
//!
//! Layout:
//! - file: `"cook"`, page count (u32 BE), page sizes (u32 BE each), pages, checksum, footer
//! - page: `00 00 01 00`, cookie count (u32 LE), cookie offsets (u32 LE, from page start)
//! - cookie (all LE): size, version, flags, has_port, then offsets (from cookie start) of
//!   domain, name, path, value; then expiry and creation as f64 seconds since 2001-01-01.
//!   Strings are NUL-terminated.

use super::ImportedCookie;

/// Seconds between the Unix epoch and the Core Foundation epoch (2001-01-01).
pub const MAC_EPOCH_OFFSET: f64 = 978_307_200.0;

const FLAG_SECURE: u32 = 0x1;
const FLAG_HTTP_ONLY: u32 = 0x4;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a valid binarycookies file: {0}")]
pub struct FormatError(pub &'static str);

fn u32_be(b: &[u8], at: usize) -> Result<u32, FormatError> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes(s.try_into().unwrap()))
        .ok_or(FormatError("truncated header"))
}

fn u32_le(b: &[u8], at: usize) -> Result<u32, FormatError> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or(FormatError("truncated record"))
}

fn f64_le(b: &[u8], at: usize) -> Result<f64, FormatError> {
    b.get(at..at + 8)
        .map(|s| f64::from_le_bytes(s.try_into().unwrap()))
        .ok_or(FormatError("truncated date"))
}

fn c_string(record: &[u8], offset: u32) -> Result<String, FormatError> {
    let start = offset as usize;
    let rest = record
        .get(start..)
        .ok_or(FormatError("string offset out of range"))?;
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// Parses every cookie in the file, including expired ones.
pub fn parse(bytes: &[u8]) -> Result<Vec<ImportedCookie>, FormatError> {
    if bytes.get(..4) != Some(b"cook") {
        return Err(FormatError("missing \"cook\" magic"));
    }
    let pages = u32_be(bytes, 4)? as usize;
    if pages > 100_000 {
        return Err(FormatError("implausible page count"));
    }
    let mut sizes = Vec::with_capacity(pages);
    for i in 0..pages {
        sizes.push(u32_be(bytes, 8 + i * 4)? as usize);
    }

    let mut cookies = Vec::new();
    let mut page_start = 8 + pages * 4;
    for size in sizes {
        let page = bytes
            .get(page_start..page_start + size)
            .ok_or(FormatError("page extends past end of file"))?;
        parse_page(page, &mut cookies)?;
        page_start += size;
    }
    Ok(cookies)
}

fn parse_page(page: &[u8], out: &mut Vec<ImportedCookie>) -> Result<(), FormatError> {
    if page.get(..4) != Some(&[0, 0, 1, 0]) {
        return Err(FormatError("bad page header"));
    }
    let count = u32_le(page, 4)? as usize;
    for i in 0..count {
        let offset = u32_le(page, 8 + i * 4)? as usize;
        let size = u32_le(page, offset)? as usize;
        let record = page
            .get(offset..offset + size)
            .ok_or(FormatError("cookie extends past end of page"))?;
        out.push(parse_cookie(record)?);
    }
    Ok(())
}

fn parse_cookie(r: &[u8]) -> Result<ImportedCookie, FormatError> {
    let flags = u32_le(r, 8)?;
    Ok(ImportedCookie {
        domain: c_string(r, u32_le(r, 16)?)?,
        name: c_string(r, u32_le(r, 20)?)?,
        path: c_string(r, u32_le(r, 24)?)?,
        value: c_string(r, u32_le(r, 28)?)?,
        expires: f64_le(r, 40)? + MAC_EPOCH_OFFSET,
        secure: flags & FLAG_SECURE != 0,
        http_only: flags & FLAG_HTTP_ONLY != 0,
    })
}

/// Writes cookies in the same format. Used by tests to check the parser round-trips.
#[cfg(test)]
pub fn encode(cookies: &[ImportedCookie]) -> Vec<u8> {
    let mut page = Vec::new();
    page.extend_from_slice(&[0, 0, 1, 0]);
    page.extend_from_slice(&(cookies.len() as u32).to_le_bytes());
    let header_len = 8 + cookies.len() * 4 + 4;
    let records: Vec<Vec<u8>> = cookies
        .iter()
        .map(|c| {
            let mut strings = Vec::new();
            let mut offsets = Vec::new();
            for s in [&c.domain, &c.name, &c.path, &c.value] {
                offsets.push(56 + strings.len() as u32);
                strings.extend_from_slice(s.as_bytes());
                strings.push(0);
            }
            let size = 56 + strings.len() as u32;
            let flags = (c.secure as u32) | ((c.http_only as u32) << 2);
            let mut rec = Vec::new();
            for v in [
                size, 0, flags, 0, offsets[0], offsets[1], offsets[2], offsets[3],
            ] {
                rec.extend_from_slice(&v.to_le_bytes());
            }
            rec.extend_from_slice(&[0; 8]);
            rec.extend_from_slice(&(c.expires - MAC_EPOCH_OFFSET).to_le_bytes());
            rec.extend_from_slice(&0f64.to_le_bytes());
            rec.extend_from_slice(&strings);
            rec
        })
        .collect();
    let mut offset = header_len;
    for rec in &records {
        page.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += rec.len();
    }
    page.extend_from_slice(&[0; 4]);
    for rec in &records {
        page.extend_from_slice(rec);
    }
    let mut file = b"cook".to_vec();
    file.extend_from_slice(&1u32.to_be_bytes());
    file.extend_from_slice(&(page.len() as u32).to_be_bytes());
    file.extend_from_slice(&page);
    file.extend_from_slice(&[0; 4]); // checksum (not verified)
    file.extend_from_slice(&[0x07, 0x17, 0x20, 0x05, 0, 0, 0, 0x4b]);
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, domain: &str, secure: bool, http_only: bool) -> ImportedCookie {
        ImportedCookie {
            name: name.into(),
            value: format!("{name}-value"),
            domain: domain.into(),
            path: "/".into(),
            expires: 2_000_000_000.0,
            secure,
            http_only,
        }
    }

    #[test]
    fn round_trips() {
        let cookies = vec![
            cookie("session", ".example.com", true, true),
            cookie("theme", "news.example.org", false, false),
            cookie("csrf", ".example.com", true, false),
        ];
        assert_eq!(parse(&encode(&cookies)).unwrap(), cookies);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"nope").is_err());
        let mut truncated = encode(&[cookie("a", "b.c", false, false)]);
        truncated.truncate(30);
        assert!(parse(&truncated).is_err());
    }
}
