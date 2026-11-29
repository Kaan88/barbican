//! The automation channel's `screenshot PATH`: the frame the window just drew, written as a PNG.
//! The host draws into a premultiplied BGRA bitmap (`mdshared_text::Bitmap`, the painter's
//! `bmp`); the chrome marked for the backdrop carries a key in its alpha, so the picture is
//! written opaque, as the window looks without Mica behind it.

/// Writes `w` x `h` premultiplied BGRA pixels to `path` as an opaque RGBA PNG.
pub fn write_png(path: &std::path::Path, w: u32, h: u32, bgra: &[u8]) -> Result<(), String> {
    let need = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or("too large")?;
    if w == 0 || h == 0 || bgra.len() < need { return Err(format!("no frame ({w} x {h}, {} bytes)", bgra.len())); }
    let mut rgba = Vec::with_capacity(need);
    for px in bgra[..need].chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_round_trips_as_opaque_rgba() {
        let dir = crate::platform::config_dir().join("shot-test");
        let path = dir.join("one.png");
        // two pixels: blue (BGRA 255,0,0) and a keyed chrome pixel (alpha 1)
        let bgra = [255, 0, 0, 255, 10, 20, 30, 1];
        write_png(&path, 2, 1, &bgra).unwrap();
        let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..8], &[0, 0, 255, 255, 30, 20, 10, 255]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_short_buffer_is_refused() {
        let p = std::path::Path::new("unused.png");
        assert!(write_png(p, 2, 2, &[0; 8]).is_err());
        assert!(write_png(p, 0, 0, &[]).is_err());
        assert!(!p.exists());
    }
}
