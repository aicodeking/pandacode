//! Bounded inspection of inline raster containers, without decoding their pixel data.

const MAX_FONT_DECODED_BYTES: usize = 128 * 1024;

const MAX_SIDE: u32 = 4096;
const MAX_IMAGE_PIXELS: u32 = 4_194_304;

pub(super) fn raster_pixels(mime: &str, bytes: &[u8]) -> Option<u32> {
    let dimensions = match mime {
        "image/png" => png_dimensions(bytes)?,
        "image/jpeg" | "image/jpg" => jpeg_dimensions(bytes)?,
        "image/gif" => gif_dimensions(bytes)?,
        "image/webp" => webp_dimensions(bytes)?,
        "image/bmp" => bmp_dimensions(bytes)?,
        "image/x-icon" | "image/vnd.microsoft.icon" => return ico_pixels(bytes),
        "image/avif" => return avif_pixels(bytes),
        _ => return None,
    };
    pixels(dimensions)
}

fn pixels((width, height): (u32, u32)) -> Option<u32> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let area = width * height;
    (area <= MAX_IMAGE_PIXELS).then_some(area)
}

fn take<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(len)?;
    *rest = tail;
    Some(head)
}

fn be32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn le32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn le16(bytes: &[u8]) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        bytes.get(..2)?.try_into().ok()?,
    )))
}

fn be16(bytes: &[u8]) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        bytes.get(..2)?.try_into().ok()?,
    )))
}

/// The byte charge for an uncompressed SFNT with a bounded, disjoint table directory.
pub(super) fn decoded_font_bytes(mime: &str, bytes: &[u8]) -> Option<usize> {
    let size = bytes.len();
    if !(12..=MAX_FONT_DECODED_BYTES).contains(&size) {
        return None;
    }
    match (mime, &bytes[..4]) {
        ("font/ttf", b"\0\x01\0\0" | b"true") | ("font/otf", b"OTTO") => {
            let tables = table_count(&bytes[4..])?;
            let directory_end = 12 + tables * 16;
            let mut reconstructed = directory_end;
            let mut ranges = Vec::with_capacity(tables);
            for entry in bytes.get(12..directory_end)?.as_chunks::<16>().0 {
                let offset = be32(&entry[8..])? as usize;
                let length = be32(&entry[12..])? as usize;
                ranges.push(font_range(offset, length, directory_end, size)?);
                reconstructed = add_table_size(reconstructed, length)?;
            }
            disjoint_ranges(&mut ranges)?;
            Some(size.max(reconstructed))
        }
        _ => None,
    }
}

fn table_count(bytes: &[u8]) -> Option<usize> {
    let count = be16(bytes)? as usize;
    (1..=64).contains(&count).then_some(count)
}

fn font_range(offset: usize, length: usize, min: usize, size: usize) -> Option<(usize, usize)> {
    let end = offset.checked_add(length)?;
    (offset >= min && length > 0 && end <= size).then_some((offset, end))
}

fn disjoint_ranges(ranges: &mut [(usize, usize)]) -> Option<()> {
    ranges.sort_unstable();
    ranges
        .windows(2)
        .all(|pair| pair[0].1 <= pair[1].0)
        .then_some(())
}

fn add_table_size(total: usize, length: usize) -> Option<usize> {
    let total = total.checked_add(length.checked_add(3)? & !3)?;
    (total <= MAX_FONT_DECODED_BYTES).then_some(total)
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut dimensions = None;
    let mut has_data = false;
    while !rest.is_empty() {
        let len = be32(take(&mut rest, 4)?)? as usize;
        let chunk = take(&mut rest, len.checked_add(4)?)?;
        let checksum = be32(take(&mut rest, 4)?)?;
        let mut crc = flate2::Crc::new();
        crc.update(chunk);
        if crc.sum() != checksum {
            return None;
        }
        let (kind, data) = chunk.split_at(4);
        match kind {
            b"IHDR" if dimensions.is_none() && data.len() == 13 => {
                let size = (be32(data)?, be32(&data[4..])?);
                pixels(size)?;
                let valid_depth = match data[9] {
                    0 => matches!(data[8], 1 | 2 | 4 | 8 | 16),
                    3 => matches!(data[8], 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(data[8], 8 | 16),
                    _ => false,
                };
                if !valid_depth || data[10..12] != [0, 0] || data[12] > 1 {
                    return None;
                }
                dimensions = Some(size);
            }
            b"IHDR" | b"acTL" | b"fcTL" | b"fdAT" => return None,
            _ if dimensions.is_none() => return None,
            b"IDAT" => has_data |= !data.is_empty(),
            b"IEND" => {
                return (has_data && data.is_empty() && rest.is_empty()).then_some(dimensions?)
            }
            _ => {}
        }
    }
    None
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
    let mut dimensions = None;
    let mut scan = false;
    let mut has_data = false;
    loop {
        if scan {
            let marker = rest.iter().position(|&byte| byte == 0xff)?;
            has_data |= marker > 0;
            rest = &rest[marker..];
        }
        rest = rest.strip_prefix(b"\xff")?;
        while let Some(tail) = rest.strip_prefix(b"\xff") {
            rest = tail;
        }
        let marker = take(&mut rest, 1)?[0];
        match marker {
            0 if scan => {
                has_data = true;
                continue;
            }
            0xd0..=0xd7 if scan => continue,
            0xd9 => return (has_data && rest.is_empty()).then_some(dimensions?),
            // SOI can only start a file. DNL would redefine the height after the frame header.
            0 | 0xd0..=0xd8 | 0xdc => return None,
            _ => {}
        }
        scan = false;
        let len = be16(take(&mut rest, 2)?)?.checked_sub(2)?;
        let data = take(&mut rest, len as usize)?;
        match marker {
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                if dimensions.is_some()
                    || data.len() < 6
                    || !matches!(data[0], 8 | 12 | 16)
                    || !(1..=4).contains(&data[5])
                    || data.len() != 6 + usize::from(data[5]) * 3
                {
                    return None;
                }
                let size = (be16(&data[3..])?, be16(&data[1..])?);
                pixels(size)?;
                dimensions = Some(size);
            }
            0xda => {
                dimensions?;
                let components = usize::from(*data.first()?);
                if components == 0 || data.len() != 4 + components * 2 {
                    return None;
                }
                scan = true;
            }
            _ => {}
        }
    }
}

fn gif_color_table(rest: &mut &[u8], flags: u8) -> Option<()> {
    if flags & 0x80 != 0 {
        take(rest, 3 * (2 << (flags & 7)))?;
    }
    Some(())
}

fn gif_subblocks(rest: &mut &[u8]) -> Option<()> {
    loop {
        let len = usize::from(take(rest, 1)?[0]);
        if len == 0 {
            return Some(());
        }
        take(rest, len)?;
    }
}

fn gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes
        .strip_prefix(b"GIF87a")
        .or_else(|| bytes.strip_prefix(b"GIF89a"))?;
    let screen = take(&mut rest, 7)?;
    let size = (le16(screen)?, le16(&screen[2..])?);
    pixels(size)?;
    gif_color_table(&mut rest, screen[4])?;
    let mut has_frame = false;
    loop {
        match take(&mut rest, 1)?[0] {
            0x21 => {
                take(&mut rest, 1)?; // Extension label.
                gif_subblocks(&mut rest)?;
            }
            0x2c if !has_frame => {
                let frame = take(&mut rest, 9)?;
                let (width, height) = (le16(&frame[4..])?, le16(&frame[6..])?);
                if width == 0
                    || height == 0
                    || le16(frame)? + width > size.0
                    || le16(&frame[2..])? + height > size.1
                {
                    return None;
                }
                gif_color_table(&mut rest, frame[8])?;
                if !matches!(take(&mut rest, 1)?[0], 2..=8) || *rest.first()? == 0 {
                    return None;
                }
                gif_subblocks(&mut rest)?;
                has_frame = true;
            }
            0x3b => return (has_frame && rest.is_empty()).then_some(size),
            _ => return None,
        }
    }
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"RIFF")?;
    let len = le32(take(&mut rest, 4)?)? as usize;
    if len != rest.len() {
        return None;
    }
    rest = rest.strip_prefix(b"WEBP")?;
    let mut canvas = None;
    let mut frame = None;
    let mut first_chunk = true;
    while !rest.is_empty() {
        let is_first = first_chunk;
        first_chunk = false;
        let kind = take(&mut rest, 4)?;
        let len = le32(take(&mut rest, 4)?)? as usize;
        let data = take(&mut rest, len)?;
        take(&mut rest, len % 2)?;
        match kind {
            b"ANIM" | b"ANMF" => return None,
            b"VP8X" => {
                if !is_first || data.len() != 10 || be32(data)? & 0xc3ff_ffff != 0 {
                    return None;
                }
                let width = le32(&data[4..])? & 0x00ff_ffff;
                let height = le32(&data[6..])? >> 8;
                canvas = Some((width + 1, height + 1));
                pixels(canvas?)?;
            }
            b"VP8 " | b"VP8L" => {
                if frame.is_some() {
                    return None;
                }
                frame = Some(if kind == b"VP8 " {
                    let tag = le32(data)? & 0x00ff_ffff;
                    let partition = (tag >> 5) as usize;
                    if tag & 1 != 0
                        || data.get(3..6)? != b"\x9d\x01\x2a"
                        || data.len() <= 10
                        || partition == 0
                        || partition > data.len() - 10
                    {
                        return None;
                    }
                    (le16(&data[6..])? & 0x3fff, le16(&data[8..])? & 0x3fff)
                } else {
                    let data = data.strip_prefix(b"\x2f")?;
                    let header = le32(data)?;
                    if header >> 29 != 0 || data.len() <= 4 {
                        return None;
                    }
                    ((header & 0x3fff) + 1, ((header >> 14) & 0x3fff) + 1)
                });
            }
            _ => {}
        }
    }
    let frame = frame?;
    canvas.is_none_or(|size| size == frame).then_some(frame)
}

struct BitmapHeader {
    width: u32,
    height: u32,
    depth: u32,
    compression: u32,
    image_len: usize,
    data_start: usize,
}

fn bitmap_header(bytes: &[u8]) -> Option<BitmapHeader> {
    let header_len = le32(bytes)? as usize;
    let header = bytes.get(..header_len)?;
    let (width, height, planes, depth, compression, image_len, colors, palette_entry_len) =
        match header_len {
            12 => (
                le16(&header[4..])?,
                le16(&header[6..])?,
                le16(&header[8..])?,
                le16(&header[10..])?,
                0,
                0,
                0,
                3,
            ),
            40 | 52 | 56 | 108 | 124 => {
                let width = u32::try_from(le32(&header[4..])? as i32).ok()?;
                let height = (le32(&header[8..])? as i32).unsigned_abs();
                (
                    width,
                    height,
                    le16(&header[12..])?,
                    le16(&header[14..])?,
                    le32(&header[16..])?,
                    le32(&header[20..])? as usize,
                    le32(&header[32..])?,
                    4,
                )
            }
            _ => return None,
        };
    if planes != 1
        || !matches!(depth, 1 | 4 | 8 | 16 | 24 | 32)
        || !matches!(
            (compression, depth),
            (0, _) | (1, 8) | (2, 4) | (3 | 6, 16 | 32)
        )
    {
        return None;
    }
    let colors = if colors == 0 && depth <= 8 {
        1 << depth
    } else {
        colors
    };
    let mask_len = match (header_len, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let palette_len = (colors as usize).checked_mul(palette_entry_len)?;
    let data_start = (header_len + mask_len).checked_add(palette_len)?;
    Some(BitmapHeader {
        width,
        height,
        depth,
        compression,
        image_len,
        data_start,
    })
}

fn bitmap_bytes(width: u32, height: u32, depth: u32) -> usize {
    ((width * depth).div_ceil(32) * 4 * height) as usize
}

fn bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    bytes.strip_prefix(b"BM")?;
    if le32(bytes.get(2..)?)? as usize != bytes.len() {
        return None;
    }
    let data_start = (le32(bytes.get(10..)?)? as usize).checked_sub(14)?;
    let dib = bytes.get(14..)?;
    let h = bitmap_header(dib)?;
    let size = (h.width, h.height);
    pixels(size)?;
    let available = dib.get(data_start..)?.len();
    let needed = if matches!(h.compression, 1 | 2) {
        h.image_len
    } else {
        bitmap_bytes(h.width, h.height, h.depth)
    };
    (data_start >= h.data_start && needed > 0 && available >= needed).then_some(size)
}

fn ico_pixels(bytes: &[u8]) -> Option<u32> {
    let mut rest = bytes.strip_prefix(b"\0\0\x01\0")?;
    let count = le16(take(&mut rest, 2)?)? as usize;
    let directory_end = 6 + 16 * count;
    let directory = take(&mut rest, 16 * count)?;
    let mut frames = Vec::with_capacity(count);
    for entry in directory.as_chunks::<16>().0 {
        let side = |b| if b == 0 { 256 } else { u32::from(b) };
        let expected = (side(entry[0]), side(entry[1]));
        let offset = le32(&entry[12..])? as usize;
        let len = le32(&entry[8..])? as usize;
        frames.push((offset, offset.checked_add(len)?, expected));
    }
    // Each embedded file is inspected once. Overlapping offsets could repeatedly
    // rescan the same contents without using the pixel budget of a large image.
    frames.sort_unstable_by_key(|&(start, _, _)| start);
    let mut end = directory_end;
    let mut total = 0;
    for (offset, frame_end, expected) in frames {
        if offset < end {
            return None;
        }
        let frame = bytes.get(offset..frame_end)?;
        end = frame_end;
        let size = if frame.starts_with(b"\x89PNG") {
            png_dimensions(frame)?
        } else {
            let h = bitmap_header(frame)?;
            let height = h.height / 2;
            let size = (h.width, height);
            if size != expected
                || h.height % 2 != 0
                || !matches!(h.compression, 0 | 3 | 6)
                || frame.get(h.data_start..)?.len() < bitmap_bytes(h.width, height, h.depth)
            {
                return None;
            }
            size
        };
        if size != expected {
            return None;
        }
        total += pixels(size)?;
        if total > MAX_IMAGE_PIXELS {
            return None;
        }
    }
    (total > 0).then_some(total)
}

/// Only normal-sized ISO BMFF boxes are accepted, matching the other preview renderers.
struct AvifBox<'a> {
    kind: &'a [u8],
    data: &'a [u8],
    offset: usize,
}

fn avif_boxes(mut rest: &[u8], mut offset: usize) -> Option<Vec<AvifBox<'_>>> {
    let mut boxes = Vec::new();
    while !rest.is_empty() {
        let length = be32(rest)? as usize;
        let payload = take(&mut rest, length)?;
        let kind = payload.get(4..8)?;
        if matches!(kind, b"moov" | b"mvex" | b"trak") {
            return None;
        }
        boxes.push(AvifBox {
            kind,
            data: &payload[8..],
            offset: offset + 8,
        });
        offset += length;
    }
    Some(boxes)
}

fn only_box<'a, 'b>(boxes: &'a [AvifBox<'b>], kind: &[u8]) -> Option<&'a AvifBox<'b>> {
    let mut found = boxes.iter().filter(|item| item.kind == kind);
    let item = found.next()?;
    found.next().is_none().then_some(item)
}

fn read_be(rest: &mut &[u8], size: usize) -> Option<usize> {
    Some(
        take(rest, size)?
            .iter()
            .fold(0, |value, byte| (value << 8) | usize::from(*byte)),
    )
}

fn sequence_header_pixels(bytes: &[u8]) -> Option<u32> {
    let mut bit = 0;
    let mut read = |count| {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = bytes.get(bit / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - bit % 8)) & 1);
            bit += 1;
        }
        Some(value)
    };
    if bytes.len() < 3 || read(3)? > 2 || read(1)? == 0 {
        return None;
    }
    if read(1)? != 0 {
        read(5)?;
    } else {
        // One operating point, without timing or display-delay metadata.
        if bytes.len() < 5 || read(1)? != 0 || read(1)? != 0 || read(5)? != 0 {
            return None;
        }
        read(12)?;
        if read(5)? > 7 {
            read(1)?;
        }
    }
    let width_bits = read(4)? + 1;
    let height_bits = read(4)? + 1;
    pixels((read(width_bits)? + 1, read(height_bits)? + 1))
}

fn av1_still_pixels(mut rest: &[u8]) -> Option<u32> {
    let mut coded = None;
    let mut frame = false;
    while !rest.is_empty() {
        let header = take(&mut rest, 1)?[0];
        if header & 0x85 != 0 || header & 2 == 0 {
            return None;
        }
        let mut length = 0;
        for shift in [0, 7, 14, 21] {
            let part = take(&mut rest, 1)?[0];
            length |= usize::from(part & 127) << shift;
            if part & 128 == 0 {
                break;
            }
            if shift == 21 {
                return None;
            }
        }
        let payload = take(&mut rest, length)?;
        match (header >> 3) & 15 {
            1 if coded.is_none() => coded = Some(sequence_header_pixels(payload)?),
            3 | 6 if coded.is_some() && !frame && length != 0 => frame = true,
            1 | 3 | 6 => return None,
            _ => {}
        }
    }
    coded.filter(|_| frame)
}

fn avif_pixels(bytes: &[u8]) -> Option<u32> {
    let top = avif_boxes(bytes, 0)?;
    let brand = top.first()?;
    if brand.kind != b"ftyp" || brand.data.len() < 8 || brand.data.len() % 4 != 0 {
        return None;
    }
    let brands = brand
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != 1);
    if brands.clone().any(|(_, kind)| kind == b"avis")
        || !brands.clone().any(|(_, kind)| kind == b"avif")
    {
        return None;
    }
    let meta = only_box(&top, b"meta")?;
    let contents = avif_boxes(meta.data.strip_prefix(b"\0\0\0\0")?, meta.offset + 4)?;
    let iprp = only_box(&contents, b"iprp")?;
    let pitm = only_box(&contents, b"pitm")?;
    let iloc = only_box(&contents, b"iloc")?;
    let iinf = only_box(&contents, b"iinf")?;
    let primary = be16(pitm.data.strip_prefix(b"\0\0\0\0")?)?;
    if pitm.data.len() != 6 {
        return None;
    }
    let properties = avif_boxes(iprp.data, iprp.offset)?;
    let ipco = only_box(&properties, b"ipco")?;
    let properties = avif_boxes(ipco.data, ipco.offset)?;
    if !properties.iter().any(|item| item.kind == b"av1C") {
        return None;
    }
    let mut declared = 0;
    for item in properties.iter().filter(|item| item.kind == b"ispe") {
        let size = item.data.strip_prefix(b"\0\0\0\0")?;
        if size.len() != 8 {
            return None;
        }
        declared += pixels((be32(size)?, be32(&size[4..])?))?;
        if declared > MAX_IMAGE_PIXELS {
            return None;
        }
    }
    if declared == 0 {
        return None;
    }

    let infos = iinf.data.strip_prefix(b"\0\0\0\0")?;
    let items = avif_boxes(infos.get(2..)?, iinf.offset + 6)?;
    if items.len() != be16(infos)? as usize {
        return None;
    }
    let mut ids = std::collections::HashMap::with_capacity(items.len());
    for item in items {
        if item.kind != b"infe"
            || item.data.len() < 13
            || item.data[0] != 2
            || be16(&item.data[6..])? != 0
        {
            return None;
        }
        let id = be16(&item.data[4..])?;
        let is_coded = match &item.data[8..12] {
            b"av01" => true,
            b"Exif" | b"mime" => false,
            _ => return None,
        };
        if ids.insert(id, is_coded).is_some() {
            return None;
        }
    }
    if ids.get(&primary) != Some(&true) {
        return None;
    }

    let idat = only_box(&contents, b"idat");
    let mdat = only_box(&top, b"mdat");
    let mut location = iloc.data;
    let header = take(&mut location, 8)?;
    let version = header[0];
    let offset_size = usize::from(header[4] >> 4);
    let length_size = usize::from(header[4] & 15);
    let base_size = usize::from(header[5] >> 4);
    if version > 1
        || header[5] & 15 != 0
        || [offset_size, length_size, base_size]
            .into_iter()
            .any(|size| size > 4)
        || be16(&header[6..])? as usize != ids.len()
    {
        return None;
    }
    let mut coded = 0;
    let mut coded_bytes = 0;
    while !ids.is_empty() {
        let is_coded = ids.remove(&be16(take(&mut location, 2)?)?)?;
        let method = if version == 1 {
            read_be(&mut location, 2)?
        } else {
            0
        };
        let media = match method {
            0 => mdat?,
            1 => idat?,
            _ => return None,
        };
        if read_be(&mut location, 2)? != 0 {
            return None;
        }
        let base = read_be(&mut location, base_size)?;
        if read_be(&mut location, 2)? != 1 {
            return None;
        }
        let offset = base.checked_add(read_be(&mut location, offset_size)?)?;
        let start = if method == 1 {
            offset
        } else {
            offset.checked_sub(media.offset)?
        };
        let length = read_be(&mut location, length_size)?;
        let data = media.data.get(start..start.checked_add(length)?)?;
        if data.is_empty() {
            return None;
        }
        if is_coded {
            coded_bytes += length;
            if coded_bytes > bytes.len() {
                return None;
            }
            coded += av1_still_pixels(data)?;
            if coded > MAX_IMAGE_PIXELS {
                return None;
            }
        }
    }
    location.is_empty().then_some(declared.max(coded))
}
