use png::{BitDepth, ColorType};
type Result<T> = std::result::Result<T, String>;
const MAX_PIXELS: usize = 8_847_360;
pub(super) const DIB_LIMIT: usize = MAX_PIXELS * 4 + 4096;
pub(super) const PNG_LIMIT: usize = 4 * 1024 * 1024;

pub(super) struct Image {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}
fn dimensions(w: usize, h: usize) -> Result<()> {
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || w * h > MAX_PIXELS {
        return Err("Clipboard image dimensions exceed limit".into());
    }
    Ok(())
}

impl Image {
    pub fn from_png(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > PNG_LIMIT {
            return Err("PNG too large".into());
        }
        let mut decoder = png::Decoder::new(bytes);
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|_| "Invalid PNG header")?;
        let (w, h) = (reader.info().width as usize, reader.info().height as usize);
        dimensions(w, h)?;
        if reader.info().animation_control.is_some() {
            return Err("Expected a static PNG".into());
        }
        let mut data = vec![0; reader.output_buffer_size()];
        let frame = reader
            .next_frame(&mut data)
            .map_err(|_| "Invalid PNG pixels")?;
        reader.finish().map_err(|_| "Incomplete PNG")?;
        if frame.bit_depth != BitDepth::Eight
            || frame.width as usize != w
            || frame.height as usize != h
        {
            return Err("Unsupported PNG format".into());
        }
        if frame.color_type == ColorType::Rgba {
            return Ok(Self { w, h, rgba: data });
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        match frame.color_type {
            ColorType::Rgb => {
                for p in data.as_chunks::<3>().0 {
                    rgba.extend([p[0], p[1], p[2], 255]);
                }
            }
            ColorType::Grayscale => {
                for v in data {
                    rgba.extend([v, v, v, 255]);
                }
            }
            ColorType::GrayscaleAlpha => {
                for p in data.as_chunks::<2>().0 {
                    rgba.extend([p[0], p[0], p[0], p[1]]);
                }
            }
            _ => return Err("Unexpected PNG color type".into()),
        }
        Ok(Self { w, h, rgba })
    }
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut data, self.w as u32, self.h as u32);
            encoder.set_color(ColorType::Rgba);
            encoder.set_depth(BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            encoder
                .write_header()
                .and_then(|mut w| w.write_image_data(&self.rgba))
                .map_err(|_| "PNG encoding failed")?;
        }
        if data.len() > PNG_LIMIT {
            return Err("Encoded PNG exceeds 4 MiB".into());
        }
        Ok(data)
    }
    pub fn dib(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(40 + self.rgba.len());
        for field in [
            40,
            self.w as u32,
            self.h as u32,
            1 | (32 << 16),
            0,
            self.rgba.len() as u32,
            0,
            0,
            0,
            0,
        ] {
            data.extend(field.to_le_bytes());
        }
        for row in self.rgba.chunks_exact(4 * self.w).rev() {
            for p in row.as_chunks::<4>().0 {
                let a = u32::from(p[3]);
                let blend = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
                data.extend([blend(p[2]), blend(p[1]), blend(p[0]), 0]);
            }
        }
        data
    }
    pub fn from_dib(data: &[u8]) -> Result<Self> {
        if data.len() < 40 || data.len() > DIB_LIMIT {
            return Err("Invalid DIB size".into());
        }
        let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        let header = word(0) as usize;
        let w = word(4) as usize;
        let signed_h = word(8) as i32;
        let h = signed_h.unsigned_abs() as usize;
        dimensions(w, h)?;
        let bits = word(12) >> 16;
        let compression = word(16);
        if !matches!(header, 40 | 52 | 56 | 108 | 124)
            || header > data.len()
            || word(12) & 65535 != 1
            || !matches!(bits, 24 | 32)
            || !matches!(compression, 0 | 3)
            || word(32) != 0
        {
            return Err("Expected a 24 or 32 bit RGB clipboard bitmap".into());
        }
        let mut offset = header;
        if compression == 3 {
            if bits != 32
                || data.len() < 52
                || (word(40), word(44), word(48)) != (0xff0000, 0xff00, 0xff)
            {
                return Err("Unsupported DIB color masks".into());
            }
            offset = header.max(52);
        }
        if header == 124 && (word(112) != 0 || word(116) != 0) {
            return Err("Embedded DIB profiles are unsupported".into());
        }
        let alpha = compression == 3 && header >= 56 && word(52) == 0xff000000;
        let bytes = bits as usize / 8;
        let stride = (w * bytes).next_multiple_of(4);
        if data.len() < offset + stride * h {
            return Err("Truncated clipboard bitmap".into());
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let i = offset + stride * if signed_h < 0 { y } else { h - y - 1 };
            for p in data[i..i + w * bytes].chunks_exact(bytes) {
                rgba.extend([p[2], p[1], p[0], if alpha { p[3] } else { 255 }]);
            }
        }
        Ok(Self { w, h, rgba })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_alpha_and_dib_rows() {
        let img = Image {
            w: 1,
            h: 2,
            rgba: vec![1, 2, 3, 255, 4, 5, 6, 0],
        };
        let png = img.png().unwrap();
        assert_eq!(Image::from_png(&png).unwrap().rgba, img.rgba);
        assert!(Image::from_png(&png[..png.len() / 2]).is_err());
        let mut dib = img.dib();
        assert_eq!(
            Image::from_dib(&dib).unwrap().rgba,
            [1, 2, 3, 255, 255, 255, 255, 255]
        );
        dib[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        dib[14] = 24;
        assert_eq!(
            Image::from_dib(&dib).unwrap().rgba,
            [255, 255, 255, 255, 1, 2, 3, 255]
        );
        for n in 0..dib.len() {
            assert!(Image::from_dib(&dib[..n]).is_err());
        }
        dib[8..12].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(Image::from_dib(&dib).is_err());
    }
}
