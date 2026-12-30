//! Optional idle artwork. The caller keeps the usual pictures for listening, working, stopping and confirmation.
use super::{HIGH, Picture};
use crate::annotate::Rgb;
use crate::config::{Ball, BallStyle};
use image::{ImageDecoder, RgbaImage};
use std::fs::{File, OpenOptions};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf, Prefix};

const MOST_BYTES: u64 = 4 << 20;
const MOST_SIDE: u32 = 1024;
const MOST_RENDERED: usize = 512;

/// Called only when settings or DPI change. The caller keeps the result while drawing frames.
pub(super) fn idle_icon(settings: &Ball, directory: &Path, k: f32) -> Option<Picture> {
    let size = HIGH * k;
    if !size.is_finite() || size < 8.0 || size > MOST_RENDERED as f32 {
        return None;
    }
    let (icon, side) = (settings.icon.trim(), size.floor() as usize);
    if icon.is_empty() {
        return matches!(settings.style, BallStyle::Mono).then(|| monochrome(side));
    }
    let path = local_path(icon, directory)?;
    custom(&read_local(&path)?, side)
}

/// Never ask Windows to resolve UNC, device, drive-relative, URL or alternate-stream paths.
fn local_path(written: &str, directory: &Path) -> Option<PathBuf> {
    if written.is_empty() || written.chars().any(char::is_control) || written.starts_with(['\\', '/']) {
        return None;
    }
    let path = Path::new(written);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        if written.contains(':') {
            return None;
        }
        directory.join(path)
    };
    let mut parts = joined.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return None;
    }
    let mut clean = PathBuf::from(prefix.as_os_str());
    clean.push("\\");
    for part in parts {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !clean.pop() {
                    return None;
                }
            }
            Component::Normal(name) => {
                let name = name.to_str()?;
                let stem = name.split('.').next()?.trim_end_matches([' ', '.']).to_ascii_uppercase();
                let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
                    || ["COM", "LPT"]
                        .into_iter()
                        .any(|prefix| stem.strip_prefix(prefix).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")));
                if device || name.contains(':') || name.ends_with([' ', '.']) {
                    return None;
                }
                clean.push(name);
            }
            _ => return None,
        }
    }
    clean.extension()?.to_str()?.eq_ignore_ascii_case("png").then_some(clean)
}

fn ordinary(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 == 0 // FILE_ATTRIBUTE_REPARSE_POINT: includes links to network files.
}

fn read_local(path: &Path) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    let root: Vec<u16> = path.ancestors().last()?.as_os_str().encode_wide().chain(Some(0)).collect();
    // A normal-looking drive letter may itself be a mapped network share.
    let kind = unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
    if !matches!(kind, 2 | 3 | 5 | 6) {
        return None;
    } // removable, fixed, CD-ROM, RAM disk; never remote/unknown.
    for parent in path.ancestors() {
        if !ordinary(&std::fs::symlink_metadata(parent).ok()?) {
            return None;
        }
    }
    let file: File = OpenOptions::new().read(true).custom_flags(0x0020_0000).open(path).ok()?; // OPEN_REPARSE_POINT
    let metadata = file.metadata().ok()?;
    if !ordinary(&metadata) || !metadata.is_file() || metadata.len() > MOST_BYTES {
        return None;
    }
    let mut bytes = vec![];
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MOST_BYTES).then_some(bytes)
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    if bytes.len() < 33 || bytes.len() as u64 > MOST_BYTES || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || bytes[8..12] != 13u32.to_be_bytes() || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if !(8..=MOST_SIDE).contains(&width) || !(8..=MOST_SIDE).contains(&height) || width.max(height) > width.min(height) * 8 {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MOST_SIDE);
    limits.max_image_height = Some(MOST_SIDE);
    limits.max_alloc = Some(16 << 20);
    let decoder = image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), limits).ok()?;
    if decoder.is_apng().ok()? || decoder.dimensions() != (width, height) {
        return None;
    }
    let rgba = image::DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    let count = u64::from(width) * u64::from(height);
    let alpha: u64 = rgba.pixels().map(|p| u64::from(p[3])).sum();
    let solid = rgba.pixels().filter(|p| p[3] >= 128).count() as u64;
    (alpha >= count * 255 / 100 && solid >= (count / 200).max(4)).then_some(rgba)
}

/// A light face and a dark rim remain visible against both light and dark desktops.
fn plate(side: usize, dark: bool) -> Picture {
    let mut picture = Picture::new(side, side);
    let s = side as f32;
    picture.round([0.5, 0.5, s - 1.0, s - 1.0], s / 2.0, if dark { Rgb(245, 245, 245) } else { Rgb(40, 40, 40) }, 1.0);
    let inset = (s / 44.0).max(1.0);
    picture.round([inset + 0.5, inset + 0.5, s - 2.0 * inset - 1.0, s - 2.0 * inset - 1.0], s / 2.0, if dark { Rgb(40, 40, 40) } else { Rgb(248, 248, 248) }, 1.0);
    picture
}

fn monochrome(side: usize) -> Picture {
    let mut picture = plate(side, false);
    let points = [(0.32, 0.23), (0.32, 0.68), (0.43, 0.58), (0.52, 0.78), (0.62, 0.73), (0.53, 0.54), (0.70, 0.54)].map(|(x, y)| (x * side as f32, y * side as f32));
    picture.fill([0.0, 0.0, side as f32, side as f32], Rgb(35, 35, 35), 1.0, |x, y| {
        let mut inside = false;
        let mut distance = f32::INFINITY;
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)).take(points.len()) {
            let d = (b.0 - a.0, b.1 - a.1);
            let t = (((x - a.0) * d.0 + (y - a.1) * d.1) / (d.0 * d.0 + d.1 * d.1)).clamp(0.0, 1.0);
            distance = distance.min((x - a.0 - d.0 * t).hypot(y - a.1 - d.1 * t));
            if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
                inside = !inside;
            }
        }
        if inside { -distance } else { distance }
    });
    picture
}

fn custom(bytes: &[u8], side: usize) -> Option<Picture> {
    let rgba = decode(bytes)?;
    let mut bounds = [rgba.width(), rgba.height(), 0, 0];
    let (mut light, mut weight) = (0u64, 0u64);
    for (x, y, pixel) in rgba.enumerate_pixels().filter(|(_, _, pixel)| pixel[3] >= 16) {
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x + 1), bounds[3].max(y + 1)];
        let alpha = u64::from(pixel[3]);
        light += (u64::from(pixel[0]) * 3 + u64::from(pixel[1]) * 6 + u64::from(pixel[2])) * alpha;
        weight += 10 * alpha;
    }
    if weight == 0 {
        return None;
    }
    let mut cropped = image::imageops::crop_imm(&rgba, bounds[0], bounds[1], bounds[2] - bounds[0], bounds[3] - bounds[1]).to_image();
    // Resize premultiplied colors, so transparent edges cannot create a dark or bright fringe.
    for pixel in cropped.pixels_mut() {
        for channel in 0..3 {
            pixel[channel] = ((u16::from(pixel[channel]) * u16::from(pixel[3]) + 127) / 255) as u8;
        }
    }
    let available = side as f32 * 0.68;
    let scale = available / cropped.width().max(cropped.height()) as f32;
    let (w, h) = (((cropped.width() as f32 * scale).floor() as u32).max(1), ((cropped.height() as f32 * scale).floor() as u32).max(1));
    let small = image::imageops::resize(&cropped, w, h, image::imageops::FilterType::Lanczos3);
    let icon = Picture { w: w as usize, h: h as usize, px: small.pixels().flat_map(|p| [p[2].min(p[3]), p[1].min(p[3]), p[0].min(p[3]), p[3]]).collect() };
    let mut picture = plate(side, light / weight > 150);
    picture.stamp(&icon, ((side - icon.w) as f32 / 2.0, (side - icon.h) as f32 / 2.0), icon.w as f32, 1.0, None);
    Some(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        use image::ImageEncoder;
        let pixels = color.repeat((width * height) as usize);
        let mut bytes = vec![];
        image::codecs::png::PngEncoder::new(&mut bytes).write_image(&pixels, width, height, image::ExtendedColorType::Rgba8).unwrap();
        bytes
    }

    fn clean(picture: &Picture, side: usize) {
        assert_eq!((picture.w, picture.h, picture.px.len()), (side, side, side * side * 4));
        assert!(picture.px.as_chunks::<4>().0.iter().all(|pixel| pixel[..3].iter().all(|channel| *channel <= pixel[3])));
        assert!(picture.px.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 255));
    }

    #[test]
    fn monochrome_is_bounded_premultiplied_and_has_both_light_and_dark_edges() {
        for side in [11, 44, 55, 88, 176] {
            let picture = monochrome(side);
            clean(&picture, side);
            assert!(picture.px.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 255 && pixel[0] < 50));
            assert!(picture.px.as_chunks::<4>().0.iter().any(|pixel| pixel[3] == 255 && pixel[0] > 240));
            assert!(picture.px.as_chunks::<4>().0.iter().all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]));
        }
    }

    #[test]
    fn only_local_png_paths_are_resolved_without_accessing_the_filesystem() {
        let directory = Path::new(r"C:\SayHand\settings");
        assert_eq!(local_path(r"icons\idle.PNG", directory), Some(directory.join(r"icons\idle.PNG")));
        assert_eq!(local_path(r"D:\icons\idle.png", directory), Some(PathBuf::from(r"D:\icons\idle.png")));
        for path in [
            r"\\server\share\idle.png",
            r"\\?\C:\idle.png",
            r"\\.\pipe\idle.png",
            "https://example.test/icon.png",
            "file:///C:/icon.png",
            r"C:idle.png",
            r"\idle.png",
            r"idle.png:secret",
            r"NUL.png",
            r"icons\COM1.png",
            r"idle.jpg",
            r"idle.png.",
        ] {
            assert!(local_path(path, directory).is_none(), "{path}");
        }
        assert!(local_path("idle.png", Path::new(r"\\server\share")).is_none());
    }

    #[test]
    fn malformed_oversized_or_transparent_resources_fall_back() {
        assert!(decode(b"not a png").is_none());
        assert!(decode(&png(16, 16, [255, 255, 255, 0])).is_none());
        assert!(decode(&png(16, 16, [255, 255, 255, 12])).is_none());
        assert!(decode(&png(1, 1, [0, 0, 0, 255])).is_none());
        let mut huge = png(16, 16, [0, 0, 0, 255]);
        huge[16..20].copy_from_slice(&(MOST_SIDE + 1).to_be_bytes());
        assert!(decode(&huge).is_none(), "reject dimensions before decompressing");
        assert!(decode(&vec![0; (MOST_BYTES + 1) as usize]).is_none());
        assert!(decode(&png(16, 16, [0, 0, 0, 255])[..40]).is_none());
    }

    #[test]
    fn custom_icons_fit_without_stretching_and_bgra_stays_premultiplied() {
        for color in [[255, 0, 0, 255], [255, 255, 255, 200], [0, 0, 0, 255]] {
            let picture = custom(&png(16, 32, color), 44).unwrap();
            clean(&picture, 44);
        }
        let red = custom(&png(16, 32, [255, 0, 0, 255]), 44).unwrap();
        let points: Vec<_> = red.px.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[2] > 200 && pixel[0] < 30).map(|(index, _)| (index % 44, index / 44)).collect();
        let width = points.iter().map(|p| p.0).max().unwrap() - points.iter().map(|p| p.0).min().unwrap() + 1;
        let height = points.iter().map(|p| p.1).max().unwrap() - points.iter().map(|p| p.1).min().unwrap() + 1;
        assert!(height >= width * 2 - 2, "a nonsquare icon keeps its aspect ratio");
    }

    #[test]
    fn idle_size_is_bounded_and_default_artwork_is_left_to_the_caller() {
        let mut settings = Ball::default();
        assert!(idle_icon(&settings, Path::new(r"C:\SayHand"), 1.0).is_none());
        settings.style = BallStyle::Mono;
        for k in [0.25, 1.0, 1.25, 2.0, 4.0] {
            clean(&idle_icon(&settings, Path::new(r"C:\SayHand"), k).unwrap(), (HIGH * k).floor() as usize);
        }
        for k in [0.0, -1.0, f32::NAN, f32::INFINITY, 1000.0] {
            assert!(idle_icon(&settings, Path::new(r"C:\SayHand"), k).is_none());
        }
    }
}
