use serde::Serialize;
use std::{io::Read, path::Path};
pub const MAX_BYTES: usize = 24 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInfo {
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
}

fn geometry(mime: &'static str, width: u32, height: u32) -> Result<ImageInfo, String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("Image dimensions exceed the 16 million pixel limit.".into());
    }
    Ok(ImageInfo {
        mime,
        width,
        height,
    })
}
fn be16(bytes: &[u8]) -> u32 {
    u32::from(u16::from_be_bytes([bytes[0], bytes[1]]))
}
fn le16(bytes: &[u8]) -> u32 {
    u32::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}
fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}
fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}
fn le24(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

pub fn read(path: &Path) -> Result<(ImageInfo, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Choose an image file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let info = inspect(&bytes)?;
    Ok((info, bytes))
}
pub fn inspect(bytes: &[u8]) -> Result<ImageInfo, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Image exceeds the 24 MiB limit.".into());
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png(bytes);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return gif(bytes);
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        return jpeg(bytes);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return webp(bytes);
    }
    Err("Choose a PNG, JPEG, bounded GIF or static WebP image.".into())
}
fn png(bytes: &[u8]) -> Result<ImageInfo, String> {
    let mut at = 8usize;
    let mut info = None;
    let mut has_data = false;
    while at + 12 <= bytes.len() {
        let size = be32(&bytes[at..]) as usize;
        let end = at
            .checked_add(12)
            .and_then(|value| value.checked_add(size))
            .filter(|end| *end <= bytes.len())
            .ok_or("Truncated PNG chunk.")?;
        let kind = &bytes[at + 4..at + 8];
        if info.is_none() && kind != b"IHDR" {
            return Err("PNG must start with an IHDR chunk.".into());
        }
        match kind {
            b"IHDR" => {
                if info.is_some() || size != 13 {
                    return Err("Invalid PNG header.".into());
                }
                info = Some(geometry(
                    "image/png",
                    be32(&bytes[at + 8..]),
                    be32(&bytes[at + 12..]),
                )?);
                if bytes[at + 18] != 0 || bytes[at + 19] != 0 || bytes[at + 20] > 1 {
                    return Err("Unsupported PNG coding method.".into());
                }
            }
            b"acTL" | b"fcTL" | b"fdAT" => {
                return Err("Animated PNG preview is unavailable.".into())
            }
            b"IDAT" => has_data = true,
            b"IEND" => {
                if size != 0 || !has_data || end != bytes.len() {
                    return Err("Invalid PNG ending.".into());
                }
                return info.ok_or("PNG header is missing.".into());
            }
            _ => {}
        }
        at = end;
    }
    Err("PNG data is incomplete.".into())
}
fn skip_blocks(bytes: &[u8], mut at: usize) -> Result<usize, String> {
    loop {
        let size = *bytes.get(at).ok_or("Truncated GIF data.")? as usize;
        at += 1;
        if size == 0 {
            return Ok(at);
        }
        at = at
            .checked_add(size)
            .filter(|at| *at <= bytes.len())
            .ok_or("Truncated GIF block.")?;
    }
}
fn gif(bytes: &[u8]) -> Result<ImageInfo, String> {
    if bytes.len() < 13 {
        return Err("GIF header is incomplete.".into());
    }
    let info = geometry("image/gif", le16(&bytes[6..8]), le16(&bytes[8..10]))?;
    let mut at = 13;
    if bytes[10] & 0x80 != 0 {
        at += 3 * (1usize << ((bytes[10] & 7) + 1));
    }
    let mut frames = 0;
    loop {
        match *bytes.get(at).ok_or("GIF is incomplete.")? {
            0x3b => {
                if frames == 0 || at + 1 != bytes.len() {
                    return Err("GIF must contain complete images.".into());
                }
                return Ok(info);
            }
            0x21 => {
                at = skip_blocks(bytes, at.checked_add(2).ok_or("Invalid GIF offset.")?)?;
            }
            0x2c => {
                if frames >= 120
                    || (frames as u64 + 1) * u64::from(info.width) * u64::from(info.height)
                        > 64_000_000
                {
                    return Err("Animated GIF exceeds the frame or decoded pixel budget.".into());
                }
                let header = bytes.get(at + 1..at + 10).ok_or("Truncated GIF frame.")?;
                let left = le16(&header[..2]);
                let top = le16(&header[2..4]);
                let width = le16(&header[4..6]);
                let height = le16(&header[6..8]);
                if width == 0
                    || height == 0
                    || left + width > info.width
                    || top + height > info.height
                {
                    return Err("GIF frame leaves the image canvas.".into());
                }
                at += 10;
                if header[8] & 0x80 != 0 {
                    at += 3 * (1usize << ((header[8] & 7) + 1));
                }
                if !matches!(bytes.get(at), Some(2..=8)) {
                    return Err("Unsupported GIF LZW code size.".into());
                }
                at = skip_blocks(bytes, at + 1)?;
                frames += 1;
            }
            _ => return Err("Invalid GIF block.".into()),
        }
    }
}
fn jpeg(bytes: &[u8]) -> Result<ImageInfo, String> {
    let mut at = 2;
    let mut info = None;
    while at < bytes.len() {
        if bytes[at] != 0xff {
            return Err("Invalid JPEG marker.".into());
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or("Truncated JPEG marker.")?;
        at += 1;
        if marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length_bytes = bytes.get(at..at + 2).ok_or("Truncated JPEG segment.")?;
        let length = be16(length_bytes) as usize;
        if length < 2 {
            return Err("Invalid JPEG segment length.".into());
        }
        let end = at
            .checked_add(length)
            .filter(|end| *end <= bytes.len())
            .ok_or("Truncated JPEG segment.")?;
        if matches!(marker, 0xc0 | 0xc1 | 0xc2) {
            if length < 8 || info.is_some() {
                return Err("Invalid JPEG frame.".into());
            }
            let components = bytes[at + 7] as usize;
            if !matches!(components, 1 | 3 | 4) || length != 8 + 3 * components {
                return Err("Unsupported JPEG components.".into());
            }
            info = Some(geometry(
                "image/jpeg",
                be16(&bytes[at + 5..at + 7]),
                be16(&bytes[at + 3..at + 5]),
            )?);
        }
        if marker == 0xda {
            if !bytes.ends_with(&[0xff, 0xd9]) {
                return Err("JPEG end marker is missing.".into());
            }
            return info.ok_or("JPEG frame header is missing.".into());
        }
        at = end;
    }
    Err("JPEG scan is missing or unsupported.".into())
}
fn webp(bytes: &[u8]) -> Result<ImageInfo, String> {
    if le32(&bytes[4..8]) as usize + 8 != bytes.len() {
        return Err("Invalid WebP container size.".into());
    }
    let mut at = 12;
    let mut canvas = None;
    let mut image = None;
    while at + 8 <= bytes.len() {
        let kind = &bytes[at..at + 4];
        let size = le32(&bytes[at + 4..at + 8]) as usize;
        let end = at
            .checked_add(8)
            .and_then(|value| value.checked_add(size))
            .filter(|end| *end <= bytes.len())
            .ok_or("Truncated WebP chunk.")?;
        let data = &bytes[at + 8..end];
        match kind {
            b"ANIM" | b"ANMF" => return Err("Animated WebP preview is unavailable.".into()),
            b"VP8X" => {
                if data.len() != 10 || data[0] & 2 != 0 || canvas.is_some() {
                    return Err("Unsupported WebP extended header.".into());
                }
                canvas = Some(geometry(
                    "image/webp",
                    le24(&data[4..7]) + 1,
                    le24(&data[7..10]) + 1,
                )?);
            }
            b"VP8 " => {
                if image.is_some()
                    || data.len() < 10
                    || &data[3..6] != b"\x9d\x01\x2a"
                    || data[0] & 1 != 0
                {
                    return Err("Invalid WebP VP8 frame.".into());
                }
                image = Some(geometry(
                    "image/webp",
                    le16(&data[6..8]) & 0x3fff,
                    le16(&data[8..10]) & 0x3fff,
                )?);
            }
            b"VP8L" => {
                if image.is_some() || data.len() < 5 || data[0] != 0x2f {
                    return Err("Invalid WebP lossless frame.".into());
                }
                let bits = le32(&data[1..5]);
                if bits >> 29 != 0 {
                    return Err("Unsupported WebP lossless version.".into());
                }
                image = Some(geometry(
                    "image/webp",
                    (bits & 0x3fff) + 1,
                    ((bits >> 14) & 0x3fff) + 1,
                )?);
            }
            _ => {}
        }
        at = end.checked_add(size & 1).ok_or("Invalid WebP padding.")?;
    }
    if at != bytes.len() {
        return Err("Truncated WebP padding.".into());
    }
    let info = image.ok_or("WebP image chunk is missing.")?;
    if canvas
        .as_ref()
        .is_some_and(|canvas| canvas.width != info.width || canvas.height != info.height)
    {
        return Err("WebP image dimensions differ from its canvas.".into());
    }
    Ok(info)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(data);
        bytes.extend_from_slice(&[0; 4]);
        bytes
    }
    fn png_fixture(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes.extend(chunk(b"IHDR", &header));
        bytes.extend(chunk(b"IDAT", &[1]));
        bytes.extend(chunk(b"IEND", &[]));
        bytes
    }
    #[test]
    fn png_geometry_and_truncated_containers() {
        assert_eq!(inspect(&png_fixture(20, 30)).unwrap().width, 20);
        assert!(inspect(&png_fixture(0, 30)).is_err());
        assert!(inspect(&png_fixture(5000, 5000)).is_err());
        let mut bytes = png_fixture(20, 30);
        bytes.pop();
        assert!(inspect(&bytes).is_err());
        assert!(inspect(&vec![0; MAX_BYTES + 1]).is_err());
    }
    #[test]
    fn gif_static_canvas_and_bounded_animation() {
        let mut bytes = b"GIF89a\x01\0\x01\0\0\0\0".to_vec();
        let frame = b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x01\0\0";
        bytes.extend_from_slice(frame);
        bytes.push(0x3b);
        assert_eq!(inspect(&bytes).unwrap().mime, "image/gif");
        bytes.pop();
        bytes.extend_from_slice(frame);
        bytes.push(0x3b);
        assert!(inspect(&bytes).is_ok());
        bytes.pop();
        for _ in 0..119 {
            bytes.extend_from_slice(frame);
        }
        bytes.push(0x3b);
        assert!(inspect(&bytes).is_err());
    }
    #[test]
    fn lossless_webp_and_declared_size() {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&18u32.to_le_bytes());
        bytes.extend_from_slice(b"WEBPVP8L");
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(&[0x2f, 0, 0, 0, 0, 0]);
        assert_eq!(inspect(&bytes).unwrap().height, 1);
        bytes.pop();
        assert!(inspect(&bytes).is_err());
    }
    #[test]
    fn signature_drives_type_and_bounded_file_read() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("misnamed.jpg");
        std::fs::write(&path, png_fixture(2, 3)).unwrap();
        assert_eq!(read(&path).unwrap().0.mime, "image/png");
        assert!(inspect(b"not an image").is_err());
    }
}

#[cfg(test)]
mod unsafe_container_tests {
    use super::*;
    #[test]
    fn apng_and_webp_animation_are_explicitly_rejected() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        png.extend_from_slice(&[0; 4]);
        png.extend_from_slice(&8u32.to_be_bytes());
        png.extend_from_slice(b"acTL");
        png.extend_from_slice(&[0; 12]);
        assert!(inspect(&png).unwrap_err().contains("Animated PNG"));
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&18u32.to_le_bytes());
        webp.extend_from_slice(b"WEBPANIM");
        webp.extend_from_slice(&6u32.to_le_bytes());
        webp.extend_from_slice(&[0; 6]);
        assert!(inspect(&webp).unwrap_err().contains("Animated WebP"));
    }
    #[test]
    fn gif_frame_cannot_escape_canvas() {
        let bytes = b"GIF89a\x01\0\x01\0\0\0\0\x2c\x01\0\0\0\x01\0\x01\0\0\x02\x01\0\0\x3b";
        assert!(inspect(bytes).unwrap_err().contains("canvas"));
    }
    #[test]
    fn jpeg_dimensions_are_checked_before_browser_decode() {
        let bytes = [
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 2, 0, 3, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1, 0,
            0, 63, 0, 0xff, 0xd9,
        ];
        let info = inspect(&bytes).unwrap();
        assert_eq!((info.mime, info.width, info.height), ("image/jpeg", 3, 2));
        assert!(inspect(&bytes[..bytes.len() - 1]).is_err());
    }
}

/// Decode only the first frame for a small inert PNG thumbnail. The validated original
/// may still be displayed by the browser to preserve bounded GIF animation.
pub fn thumbnail(bytes: &[u8], info: &ImageInfo) -> Result<Vec<u8>, String> {
    use image::{ImageFormat, ImageReader, Limits};
    use std::io::Cursor;
    let actual = inspect(bytes)?;
    if &actual != info {
        return Err("Image metadata changed before thumbnail generation.".into());
    }
    let format = match actual.mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::WebP,
        _ => return Err("Unsupported thumbnail format.".into()),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(actual.width);
    limits.max_image_height = Some(actual.height);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|error| format!("Could not decode image thumbnail: {error}"))?;
    if decoded.width() != actual.width || decoded.height() != actual.height {
        return Err("Decoded image dimensions differ from its header.".into());
    }
    let small = decoded.thumbnail(320, 320);
    let mut output = Cursor::new(Vec::new());
    small
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let bytes = output.into_inner();
    if bytes.len() > 1024 * 1024 {
        return Err("Encoded thumbnail exceeds the 1 MiB limit.".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    #[test]
    fn thumbnail_decodes_and_downsizes_real_png() {
        use std::io::Cursor;
        let image = image::DynamicImage::new_rgba8(640, 480);
        let mut encoded = Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let bytes = encoded.into_inner();
        let info = inspect(&bytes).unwrap();
        let thumb = thumbnail(&bytes, &info).unwrap();
        let thumb_info = inspect(&thumb).unwrap();
        assert_eq!((thumb_info.width, thumb_info.height), (320, 240));
        let mut wrong = info;
        wrong.width += 1;
        assert!(thumbnail(&bytes, &wrong).is_err());
    }
    #[test]
    fn animated_gif_pixel_budget_counts_entire_canvas_per_frame() {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend_from_slice(&4000u16.to_le_bytes());
        bytes.extend_from_slice(&4000u16.to_le_bytes());
        bytes.extend_from_slice(&[0, 0, 0]);
        let frame = b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x01\0\0";
        for _ in 0..5 {
            bytes.extend_from_slice(frame);
        }
        bytes.push(0x3b);
        assert!(inspect(&bytes).unwrap_err().contains("budget"));
    }
}

#[cfg(test)]
mod animated_thumbnail_tests {
    use super::*;
    #[test]
    fn animated_gif_keeps_original_and_thumbnails_first_frame() {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            let frames = [
                image::Frame::new(image::RgbaImage::from_pixel(
                    8,
                    4,
                    image::Rgba([255, 0, 0, 255]),
                )),
                image::Frame::new(image::RgbaImage::from_pixel(
                    8,
                    4,
                    image::Rgba([0, 255, 0, 255]),
                )),
            ];
            encoder.encode_frames(frames).unwrap();
        }
        let info = inspect(&bytes).unwrap();
        assert_eq!(info.mime, "image/gif");
        let png = thumbnail(&bytes, &info).unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert!(bytes.starts_with(b"GIF"));
    }
}
