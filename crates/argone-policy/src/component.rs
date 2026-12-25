//! Walk the top-level custom sections of a WebAssembly component.

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Malformed;

pub(crate) struct Custom<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) data: &'a [u8],
    pub(crate) start: usize,
    pub(crate) end: usize,
}

pub(crate) struct CustomSections<'a> {
    file: &'a [u8],
    offset: usize,
}

pub(crate) fn custom_sections(file: &[u8]) -> Result<CustomSections<'_>, Malformed> {
    if !file.starts_with(COMPONENT) {
        return Err(Malformed);
    }
    Ok(CustomSections {
        file,
        offset: COMPONENT.len(),
    })
}

impl<'a> Iterator for CustomSections<'a> {
    type Item = Result<Custom<'a>, Malformed>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.offset < self.file.len() {
            match self.split_section() {
                Ok(Some(section)) => return Some(Ok(section)),
                Ok(None) => continue,
                Err(error) => {
                    self.offset = self.file.len();
                    return Some(Err(error));
                }
            }
        }
        None
    }
}

impl<'a> CustomSections<'a> {
    fn split_section(&mut self) -> Result<Option<Custom<'a>>, Malformed> {
        let start = self.offset;
        let (&id, mut body) = self.file[start..].split_first().ok_or(Malformed)?;
        let size = read_length(&mut body)?;
        let (mut section, rest) = body.split_at_checked(size).ok_or(Malformed)?;
        let end = self.file.len() - rest.len();
        self.offset = end;
        if id != 0 {
            return Ok(None);
        }
        let len = read_length(&mut section)?;
        let (name, data) = section.split_at_checked(len).ok_or(Malformed)?;
        Ok(Some(Custom {
            name,
            data,
            start,
            end,
        }))
    }
}

/// Reads an unsigned 32-bit WebAssembly length, including padded encodings.
fn read_length(bytes: &mut &[u8]) -> Result<usize, Malformed> {
    let mut value = 0u32;
    for shift in (0..=28).step_by(7) {
        let (&byte, rest) = bytes.split_first().ok_or(Malformed)?;
        *bytes = rest;
        let payload = byte & 0x7f;
        if shift == 28 && payload > 0x0f {
            return Err(Malformed);
        }
        value |= u32::from(payload) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as usize);
        }
    }
    Err(Malformed)
}

/// Writes the shortest encoding of an unsigned WebAssembly length.
pub(crate) fn write_length(bytes: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_largest_section_length() {
        let mut bytes = &b"\xff\xff\xff\xff\x0f!"[..];
        assert_eq!(read_length(&mut bytes), Ok(u32::MAX as usize));
        assert_eq!(bytes, b"!");
    }

    #[test]
    fn reads_back_every_length_width() {
        for (value, width) in [
            (0, 1),
            (0x7f, 1),
            (0x80, 2),
            (0x3fff, 2),
            (0x4000, 3),
            (0x1f_ffff, 3),
            (0x20_0000, 4),
            (0x0fff_ffff, 4),
            (0x1000_0000, 5),
            (u32::MAX, 5),
        ] {
            let mut bytes = Vec::new();
            write_length(&mut bytes, value);
            assert_eq!(bytes.len(), width, "{value}");
            let mut remaining = &bytes[..];
            assert_eq!(read_length(&mut remaining), Ok(value as usize), "{value}");
            assert!(remaining.is_empty());
        }
    }

    #[test]
    fn returns_sections_in_order_and_stops_after_an_error() {
        let file = b"\0asm\x0d\0\x01\0\x01\x01x\0\x03\x01az\0\x02\x01b\0\0\0\x02\x01c";
        let mut sections = custom_sections(file).unwrap();
        let first = sections.next().unwrap().unwrap();
        assert_eq!(first.name, b"a");
        assert_eq!(&file[first.start..first.end], b"\0\x03\x01az");
        let second = sections.next().unwrap().unwrap();
        assert_eq!(second.name, b"b");
        assert_eq!(&file[second.start..second.end], b"\0\x02\x01b");
        assert!(sections.next().unwrap().is_err());
        assert!(sections.next().is_none());
    }
}
