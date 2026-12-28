pub struct Request {
    pub op: u32,
    pub hwnd: isize,
    pub id: u32,
    pub flags: u32,
    pub callback: u32,
    pub icon: isize,
    pub tip: String,
    pub state: u32,
    pub mask: u32,
    pub version: u32,
    pub guid: u128,
}

fn dword(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

// TRAYNOTIFYDATAW uses 32-bit handles even when the receiving shell is 64-bit.
// https://geoffchappell.com/studies/windows/shell/shell32/api/shlnot/copydata.htm
pub fn parse(bytes: &[u8]) -> Option<Request> {
    let op = dword(bytes, 4)?;
    if dword(bytes, 0)? != 0x34753423 || op > 4 {
        return None;
    }

    let size = dword(bytes, 8)? as usize;
    let tip_end = match size {
        152 => 152, // V1 has only 64 UTF-16 code units.
        936 | 952 | 956 => 280,
        _ => return None,
    };
    let data = bytes.get(8..8 + size)?;
    let units = data[24..tip_end]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| u16::from_le_bytes(b))
        .take_while(|&unit| unit != 0);
    Some(Request {
        op,
        hwnd: dword(data, 4)? as i32 as isize,
        id: dword(data, 8)?,
        flags: dword(data, 12)?,
        callback: dword(data, 16)?,
        icon: dword(data, 20)? as i32 as isize,
        tip: char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
        state: dword(data, 280).unwrap_or_default(),
        mask: dword(data, 284).unwrap_or_default(),
        version: dword(data, 800).unwrap_or_default(),
        guid: if size >= 952 {
            u128::from_le_bytes(data[936..952].try_into().ok()?)
        } else {
            0
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(size: u32) -> Vec<u8> {
        let mut bytes = vec![0; 8 + size as usize];
        bytes[..4].copy_from_slice(&0x34753423u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    #[test]
    fn decodes_unicode_and_fixed_width_fields() {
        let mut bytes = packet(956);
        bytes[4] = 4;
        bytes[12..16].copy_from_slice(&(-2i32).to_le_bytes());
        bytes[16] = 42;
        bytes[20] = 0x2f;
        bytes[24..28].copy_from_slice(&0x8001u32.to_le_bytes());
        bytes[28] = 9;
        for (dst, unit) in bytes[32..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip("앱🔔\0X".encode_utf16())
        {
            dst.copy_from_slice(&unit.to_le_bytes());
        }
        bytes[288] = 1;
        bytes[292] = 3;
        bytes[808] = 4;
        bytes[944..960].fill(0xff);
        let r = parse(&bytes).unwrap();
        assert_eq!((r.op, r.hwnd, r.id, r.flags), (4, -2, 42, 0x2f));
        assert_eq!((r.callback, r.icon, r.tip.as_str()), (0x8001, 9, "앱🔔"));
        assert_eq!((r.state, r.mask, r.version, r.guid), (1, 3, 4, u128::MAX));
    }

    #[test]
    fn respects_declared_size_and_rejects_invalid_headers() {
        let mut bytes = packet(152);
        bytes[32..].fill(1);
        bytes.resize(964, 1);
        let r = parse(&bytes).unwrap();
        assert_eq!(r.tip.chars().count(), 64);
        assert_eq!((r.state, r.mask, r.version, r.guid), (0, 0, 0, 0));
        for size in [152, 936, 952, 956] {
            let valid = packet(size);
            assert!(parse(&valid).is_some());
            assert!((0..valid.len()).all(|end| parse(&valid[..end]).is_none()));
        }
        assert!(parse(&packet(153)).is_none());
        bytes[4] = 5;
        assert!(parse(&bytes).is_none());
        bytes[4] = 0;
        bytes[0] = 0;
        assert!(parse(&bytes).is_none());
    }
}
