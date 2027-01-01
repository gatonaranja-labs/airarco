//! Symphonia 0.6 demuxes unedited MP4 packets. Read just simple 1x edits
//! for audio preroll. Never treat empty edits or a cut list as codec delay.
use std::io::{self, Read, Seek, SeekFrom};
use symphonia::core::io::{MediaSource, MediaSourceStream, ReadBytes, SeekBuffered};

const LIMIT: u64 = 8 * 1024 * 1024;

pub(super) fn read(source: &mut MediaSourceStream<'_>) -> io::Result<Vec<(u32, u32)>> {
    // Retain the front index on non-seekable streams, so the demuxer can
    // consume exactly the same bytes without a second HTTP request.
    let edits = scan(source).unwrap_or_default();
    if source.seek_buffered(0) != 0 {
        source.rewind()?;
    }
    Ok(edits)
}

fn scan(source: &mut MediaSourceStream<'_>) -> Option<Vec<(u32, u32)>> {
    for _ in 0..16 {
        let size = source.read_be_u32().ok()?;
        let kind = source.read_quad_bytes().ok()?;
        let len = match size {
            1 => source.read_be_u64().ok()?.checked_sub(16)?,
            _ => u64::from(size.checked_sub(8)?),
        };
        let end = source.pos().checked_add(len)?;
        if end > i64::MAX as u64 || source.byte_len().is_some_and(|n| end > n) {
            return None;
        }
        match &kind {
            b"moov" if len <= LIMIT => {
                if end <= LIMIT {
                    source.ensure_seekback_buffer(end as usize);
                } else if !source.is_seekable() {
                    return None;
                }
                let mut data = vec![0; len as usize];
                source.read_exact(&mut data).ok()?;
                return Some(
                    children(&data, b"trak")
                        .take(128)
                        .filter_map(track_edit)
                        .collect(),
                );
            }
            b"ftyp" | b"free" | b"wide" | b"skip" if end <= 32768 => {
                source.ignore_bytes(len).ok()?
            }
            b"mdat" | b"free" | b"skip" if source.is_seekable() && source.byte_len().is_some() => {
                source.seek(SeekFrom::Start(end)).ok()?;
            }
            _ => return None,
        }
    }
    None
}

fn children<'a>(mut bytes: &'a [u8], expected: &'static [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::from_fn(move || {
        for _ in 0..1024 {
            let (header, _) = bytes.split_at_checked(8)?;
            let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
            if size < 8 {
                return None;
            }
            let (atom, rest) = bytes.split_at_checked(size)?;
            bytes = rest;
            if &header[4..] == expected {
                return Some(&atom[8..]);
            }
        }
        None
    })
}

fn track_edit(track: &[u8]) -> Option<(u32, u32)> {
    let header = children(track, b"tkhd").next()?;
    let at = match header.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    let id = u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?);
    let edits = children(track, b"edts").next()?;
    let list = children(edits, b"elst").next()?;
    Some((id, media_start(list)?))
}

fn media_start(list: &[u8]) -> Option<u32> {
    if list.get(4..8)? != 1u32.to_be_bytes() {
        return None;
    }
    let (start, rate) = match list.first()? {
        0 => (u32::from_be_bytes(list.get(12..16)?.try_into().ok()?), 16),
        1 => (
            u32::try_from(u64::from_be_bytes(list.get(16..24)?.try_into().ok()?)).ok()?,
            24,
        ),
        _ => return None,
    };
    // Limit priming to a few codec frames. A long trim needs proper seeking.
    (start <= 4096 && list.get(rate..rate + 4)? == 0x10000u32.to_be_bytes()).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignores_truncated_empty_repeated_or_nonstandard_edits() {
        for (version, rate) in [(0, 16), (1, 24)] {
            let mut entry = vec![0u8; rate + 4];
            entry[0] = version;
            entry[7] = 1;
            entry[rate - 4..rate].copy_from_slice(&1105u32.to_be_bytes());
            entry[rate + 1] = 1;
            assert_eq!(media_start(&entry), Some(1105));
            for n in 0..entry.len() {
                assert_eq!(media_start(&entry[..n]), None);
            }
            for (index, value) in [(7, 2), (rate - 4, 255), (rate + 1, 2)] {
                let mut invalid = entry.clone();
                invalid[index] = value;
                assert_eq!(media_start(&invalid), None);
            }
        }
    }
}
