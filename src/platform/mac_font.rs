// Core Text resolves system collections outside /System/Library/Fonts.
// Recent macOS can expose PingFang in HVF: a cmap but no outlines that
// ab_glyph or Typst can draw. Don't let a blank glyph mask later fallbacks.
pub fn face(postscript: &str) -> Option<(Vec<u8>, u32)> {
    outline(postscript, '简')
}

pub fn outline(postscript: &str, probe: char) -> Option<(Vec<u8>, u32)> {
    let font = core_text::font::new_from_name(postscript, 14.).ok()?;
    if font.postscript_name() != postscript || font.has_table(u32::from_be_bytes(*b"hvgl")) {
        return None;
    }
    let path = font.url()?.to_path()?;
    let bytes = std::fs::read(path).ok()?;
    let index = (0..ttf_parser::fonts_in_collection(&bytes).unwrap_or(1)).find(|&index| {
        let Ok(face) = ttf_parser::Face::parse(&bytes, index) else {
            return false;
        };
        let Some(glyph) = face.glyph_index(probe) else {
            return false;
        };
        face.glyph_bounding_box(glyph).is_some()
            && face.names().into_iter().any(|n| {
                n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME
                    && (n.name == postscript.as_bytes()
                        || n.to_string().as_deref() == Some(postscript))
            })
    })?;
    Some((bytes, index))
}

pub fn ping_fang() -> Option<(Vec<u8>, u32)> {
    face("PingFangSC-Regular")
}
