//! A minimal structural SWF reader, used only by the crate's round-trip tests: it parses the
//! header, iterates tags to verify framing, and can walk a DefineShape4 body's edge records.

pub(crate) struct Swf {
    pub version: u8,
    pub frame_rate: u16,
    pub frame_count: u16,
    pub tags: Vec<(u16, Vec<u8>)>,
}

pub(crate) fn parse(data: &[u8]) -> Result<Swf, String> {
    if data.len() < 8 {
        return Err("file too short".into());
    }
    let compressed = match &data[0..3] {
        b"FWS" => false,
        b"CWS" => true,
        _ => return Err("bad signature".into()),
    };
    let version = data[3];
    let file_len = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    let body: Vec<u8> = if compressed {
        miniz_oxide::inflate::decompress_to_vec_zlib(&data[8..]).map_err(|e| format!("inflate: {e:?}"))?
    } else {
        data[8..].to_vec()
    };
    if file_len != 8 + body.len() {
        return Err(format!("file length {file_len} != uncompressed {}", 8 + body.len()));
    }
    let mut r = BitReader::new(&body);
    r.rect()?;
    let frame_rate = r.u16()?;
    let frame_count = r.u16()?;
    let mut tags = Vec::new();
    while !r.at_end() {
        let (code, len) = r.tag_header()?;
        let tag_body = r.bytes(len)?;
        tags.push((code, tag_body));
    }
    Ok(Swf { version, frame_rate, frame_count, tags })
}

pub(crate) struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        BitReader { bytes, bit: 0 }
    }

    fn at_end(&self) -> bool {
        self.bit / 8 >= self.bytes.len()
    }

    fn bits(&mut self, n: u32) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.bytes.get(self.bit / 8).ok_or("read past end")?;
            v = (v << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(v)
    }

    fn sbits(&mut self, n: u32) -> Result<i32, String> {
        if n == 0 {
            return Ok(0);
        }
        let raw = self.bits(n)?;
        if raw >> (n - 1) & 1 == 1 {
            Ok((raw | (!0u32 << n)) as i32)
        } else {
            Ok(raw as i32)
        }
    }

    fn align(&mut self) {
        self.bit = self.bit.div_ceil(8) * 8;
    }

    fn u8(&mut self) -> Result<u8, String> {
        self.align();
        let b = *self.bytes.get(self.bit / 8).ok_or("read past end")?;
        self.bit += 8;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, String> {
        self.align();
        let i = self.bit / 8;
        let a = *self.bytes.get(i).ok_or("read past end")?;
        let b = *self.bytes.get(i + 1).ok_or("read past end")?;
        self.bit += 16;
        Ok(u16::from_le_bytes([a, b]))
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.align();
        let i = self.bit / 8;
        let mut v = [0u8; 4];
        for (k, slot) in v.iter_mut().enumerate() {
            *slot = *self.bytes.get(i + k).ok_or("read past end")?;
        }
        self.bit += 32;
        Ok(u32::from_le_bytes(v))
    }

    fn bytes(&mut self, len: usize) -> Result<Vec<u8>, String> {
        self.align();
        let i = self.bit / 8;
        let end = i.checked_add(len).ok_or("length overflow")?;
        let slice = self.bytes.get(i..end).ok_or("read past end")?;
        self.bit = end * 8;
        Ok(slice.to_vec())
    }

    fn rect(&mut self) -> Result<(), String> {
        self.align();
        let n = self.bits(5)?;
        for _ in 0..4 {
            self.sbits(n)?;
        }
        self.align();
        Ok(())
    }

    fn matrix(&mut self) -> Result<(), String> {
        self.align();
        if self.bits(1)? == 1 {
            let n = self.bits(5)?;
            self.sbits(n)?;
            self.sbits(n)?;
        }
        if self.bits(1)? == 1 {
            let n = self.bits(5)?;
            self.sbits(n)?;
            self.sbits(n)?;
        }
        let n = self.bits(5)?;
        self.sbits(n)?;
        self.sbits(n)?;
        self.align();
        Ok(())
    }

    fn tag_header(&mut self) -> Result<(u16, usize), String> {
        let h = self.u16()?;
        let code = h >> 6;
        let mut len = usize::from(h & 0x3f);
        if len == 0x3f {
            len = self.u32()? as usize;
        }
        Ok((code, len))
    }
}

/// Reads the shape records of a DefineShape4 body (after the ShapeId) and counts its edge
/// records, verifying the stream ends cleanly on the end-of-shape marker.
pub(crate) fn shape_edges(body: &[u8]) -> Result<(usize, usize, usize), String> {
    let mut r = BitReader::new(body);
    r.rect()?; // ShapeBounds
    r.rect()?; // EdgeBounds
    r.bits(5)?; // reserved
    r.bits(3)?; // winding + stroke flags
    let fill_count = read_count(&mut r)?;
    for _ in 0..fill_count {
        skip_fill_style(&mut r)?;
    }
    let line_count = read_count(&mut r)?;
    for _ in 0..line_count {
        skip_line_style(&mut r)?;
    }
    let fill_bits = r.bits(4)?;
    let line_bits = r.bits(4)?;

    let (mut straight, mut curved, mut moves) = (0, 0, 0);
    loop {
        let ty = r.bits(1)?;
        if ty == 1 {
            if r.bits(1)? == 1 {
                straight += 1;
                let nb = r.bits(4)? + 2;
                let general = r.bits(1)?;
                if general == 1 {
                    r.sbits(nb)?;
                    r.sbits(nb)?;
                } else {
                    r.bits(1)?; // vertical-line flag (a single delta follows either way)
                    r.sbits(nb)?;
                }
            } else {
                curved += 1;
                let nb = r.bits(4)? + 2;
                r.sbits(nb)?;
                r.sbits(nb)?;
                r.sbits(nb)?;
                r.sbits(nb)?;
            }
            continue;
        }
        // Style change record.
        if r.bits(1)? == 1 {
            return Err("new-styles record unexpected".into());
        }
        let line = r.bits(1)?;
        let fill1 = r.bits(1)?;
        let fill0 = r.bits(1)?;
        let move_to = r.bits(1)?;
        if line == 0 && fill1 == 0 && fill0 == 0 && move_to == 0 {
            break; // end-of-shape marker (six zero bits)
        }
        if move_to == 1 {
            moves += 1;
            let nb = r.bits(5)?;
            r.sbits(nb)?;
            r.sbits(nb)?;
        }
        if fill0 == 1 {
            r.bits(fill_bits)?;
        }
        if fill1 == 1 {
            r.bits(fill_bits)?;
        }
        if line == 1 {
            r.bits(line_bits)?;
        }
    }
    Ok((straight, curved, moves))
}

fn read_count(r: &mut BitReader<'_>) -> Result<usize, String> {
    let n = r.u8()?;
    if n == 0xff {
        Ok(usize::from(r.u16()?))
    } else {
        Ok(usize::from(n))
    }
}

fn skip_fill_style(r: &mut BitReader<'_>) -> Result<(), String> {
    let ty = r.u8()?;
    match ty {
        0x00 => {
            r.u32()?;
        }
        0x10 | 0x12 | 0x13 => {
            r.matrix()?;
            let header = r.u8()?;
            let n = usize::from(header & 0x0f);
            for _ in 0..n {
                r.u8()?;
                r.u32()?;
            }
            if ty == 0x13 {
                r.u16()?; // FocalPoint (FIXED8)
            }
        }
        0x40..=0x43 => {
            r.u16()?;
            r.matrix()?;
        }
        _ => return Err(format!("unknown fill style {ty:#x}")),
    }
    Ok(())
}

fn skip_line_style(r: &mut BitReader<'_>) -> Result<(), String> {
    r.u16()?; // width
    let cap = r.bits(2)?;
    let join = r.bits(2)?;
    r.bits(1)?; // has fill
    r.bits(3)?; // scale flags + pixel hinting
    r.bits(5)?; // reserved
    r.bits(1)?; // no close
    let end_cap = r.bits(2)?; // end cap style
    if join == 2 {
        r.u16()?; // miter
    }
    r.u32()?; // color (or fill type + payload; we always write a color)
    let _ = (cap, end_cap);
    Ok(())
}

/// The bitmap character ids a DefineShape4 body's fill styles refer to.
pub(crate) fn shape_bitmap_ids(body: &[u8]) -> Result<Vec<u16>, String> {
    let mut r = BitReader::new(body);
    r.rect()?;
    r.rect()?;
    r.u8()?; // flags
    let mut ids = Vec::new();
    for _ in 0..read_count(&mut r)? {
        let at = r.bit;
        let ty = r.u8()?;
        if (0x40..=0x43).contains(&ty) {
            ids.push(r.u16()?);
        }
        r.bit = at;
        skip_fill_style(&mut r)?;
    }
    Ok(ids)
}

/// The fields of a PlaceObject3 tag the tests look at.
#[derive(Debug)]
pub(crate) struct Placed {
    pub moved: bool,
    pub depth: u16,
    pub character: Option<u16>,
    /// The colour transform's alpha multiplier (8.8 fixed, 256 = 1), when it has one.
    pub alpha_mul: Option<i32>,
    pub clip: Option<u16>,
    /// The filter count, when the tag carries a filter list.
    pub filters: Option<u8>,
    /// The blend mode, read only when no filters precede it.
    pub blend: Option<u8>,
}

pub(crate) fn place_object3(body: &[u8]) -> Result<Placed, String> {
    let mut r = BitReader::new(body);
    let f1 = r.u8()?;
    let f2 = r.u8()?;
    let depth = r.u16()?;
    let character = if f1 & 0x02 != 0 { Some(r.u16()?) } else { None };
    if f1 & 0x04 != 0 {
        r.matrix()?;
    }
    let alpha_mul = if f1 & 0x08 != 0 { r.cxform_alpha_mul()? } else { None };
    if f1 & 0x10 != 0 {
        r.u16()?; // ratio
    }
    if f1 & 0x20 != 0 {
        while r.u8()? != 0 {}
    }
    let clip = if f1 & 0x40 != 0 { Some(r.u16()?) } else { None };
    let filters = if f2 & 0x01 != 0 { Some(r.u8()?) } else { None };
    let blend = if f2 & 0x02 != 0 && filters.is_none_or(|n| n == 0) { Some(r.u8()?) } else { None };
    Ok(Placed { moved: f1 & 0x01 != 0, depth, character, alpha_mul, clip, filters, blend })
}

/// A DefineSprite: its id, frame count and control tags.
pub(crate) type Sprite = (u16, u16, Vec<(u16, Vec<u8>)>);

/// A DefineSprite body's id, frame count and control tags.
pub(crate) fn sprite_tags(body: &[u8]) -> Result<Sprite, String> {
    let mut r = BitReader::new(body);
    let id = r.u16()?;
    let frames = r.u16()?;
    let mut tags = Vec::new();
    while !r.at_end() {
        let (code, len) = r.tag_header()?;
        tags.push((code, r.bytes(len)?));
    }
    Ok((id, frames, tags))
}

/// A DefineButton2 body's records as `(depth, alpha multiplier)`, for records without filters
/// or blend modes.
pub(crate) fn button_records(body: &[u8]) -> Result<Vec<(u16, Option<i32>)>, String> {
    let mut r = BitReader::new(body);
    r.u16()?; // id
    r.u8()?; // flags
    r.u16()?; // ActionOffset
    let mut out = Vec::new();
    loop {
        let flags = r.u8()?;
        if flags == 0 {
            break;
        }
        if flags & 0x30 != 0 {
            return Err("button record with filters or blend".into());
        }
        r.u16()?; // character
        let depth = r.u16()?;
        r.matrix()?;
        out.push((depth, r.cxform_alpha_mul()?));
    }
    Ok(out)
}

impl BitReader<'_> {
    /// A CXFORMWITHALPHA, returning its alpha multiplier when it has multiply terms.
    fn cxform_alpha_mul(&mut self) -> Result<Option<i32>, String> {
        self.align();
        let has_add = self.bits(1)? == 1;
        let has_mul = self.bits(1)? == 1;
        let n = self.bits(4)?;
        let mut alpha = None;
        if has_mul {
            for i in 0..4 {
                let v = self.sbits(n)?;
                if i == 3 {
                    alpha = Some(v);
                }
            }
        }
        if has_add {
            for _ in 0..4 {
                self.sbits(n)?;
            }
        }
        self.align();
        Ok(alpha)
    }
}
