//! The icon's pictures, which `deploy/release/icons/make_icons.py` draws
//! from 6529's glyph: on Windows the app's icon at the tray's sizes, with a
//! ring for a stopped service; on a Mac a template image, which macOS draws
//! in the menu bar's own color, dimmed for a stopped service.

/// The Windows tray icon, 16 to 64 pixels.
pub const TRAY: &[u8] = include_bytes!("../../../deploy/release/icons/tray.ico");
/// The same, for a stopped service.
pub const TRAY_STOPPED: &[u8] = include_bytes!("../../../deploy/release/icons/tray-stopped.ico");
/// The Mac menu bar icon, 44 pixels.
pub const MENUBAR: &[u8] = include_bytes!("../../../deploy/release/icons/menubar.ico");
/// The same, for a stopped service.
pub const MENUBAR_STOPPED: &[u8] = include_bytes!("../../../deploy/release/icons/menubar-stopped.ico");

/// RGBA pixels, row by row from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width and height.
    pub size: u32,
    /// `size * size * 4` bytes.
    pub rgba: Vec<u8>,
}

/// The sizes an `.ico` holds as 32-bit bitmaps.
///
/// # Errors
///
/// Not an icon file.
pub fn sizes(ico: &[u8]) -> Result<Vec<u32>, String> {
    let count = u16_at(ico, 4).ok_or("not an icon file")?;
    let mut out = Vec::new();
    for n in 0..usize::from(count) {
        let w = u32::from(*ico.get(6 + 16 * n).ok_or("the icon's directory is cut short")?);
        out.push(if w == 0 { 256 } else { w });
    }
    Ok(out)
}

/// The picture to show `want` pixels wide: the smallest one at least that
/// big, so no line of the glyph falls between pixels when Windows scales
/// it down, or the largest.
///
/// # Errors
///
/// Not an icon file, or no 32-bit bitmap in it.
pub fn pick(ico: &[u8], want: u32) -> Result<Image, String> {
    let all = sizes(ico)?;
    let size =
        all.iter().copied().filter(|s| *s >= want).min().or_else(|| all.iter().copied().max()).ok_or("no picture")?;
    read(ico, size)
}

/// The picture of `size` pixels, from its bitmap.
///
/// # Errors
///
/// None that size, or not a 32-bit bitmap.
pub fn read(ico: &[u8], size: u32) -> Result<Image, String> {
    let all = sizes(ico)?;
    let n = all.iter().position(|s| *s == size).ok_or_else(|| format!("no {size} pixel picture"))?;
    let entry = 6 + 16 * n;
    let at = u32_at(ico, entry + 12).ok_or("the icon's directory is cut short")? as usize;
    let dib = ico.get(at..).ok_or("a picture past the file's end")?;
    if dib.starts_with(b"\x89PNG") {
        return Err(format!("the {size} pixel picture is a PNG"));
    }
    let header = u32_at(dib, 0).ok_or("a bitmap cut short")? as usize;
    let bits = u16_at(dib, 14).ok_or("a bitmap cut short")?;
    if bits != 32 {
        return Err(format!("the {size} pixel picture has {bits} bits a pixel, not 32"));
    }
    let row = size as usize * 4;
    let pixels = dib.get(header..header + row * size as usize).ok_or("a bitmap cut short")?;
    let mut rgba = Vec::with_capacity(row * size as usize);
    // A bitmap's rows run from the bottom, in blue, green, red, alpha.
    for y in (0..size as usize).rev() {
        for px in pixels[y * row..(y + 1) * row].chunks_exact(4) {
            rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    Ok(Image { size, rgba })
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_icons_hold_each_scalings_size() {
        for ico in [TRAY, TRAY_STOPPED] {
            assert_eq!(sizes(ico).unwrap(), vec![16, 20, 24, 32, 40, 48, 64]);
        }
        for ico in [MENUBAR, MENUBAR_STOPPED] {
            assert_eq!(sizes(ico).unwrap(), vec![44]);
        }
    }

    #[test]
    fn the_size_shown_is_the_smallest_big_enough() {
        assert_eq!(pick(TRAY, 16).unwrap().size, 16);
        assert_eq!(pick(TRAY, 18).unwrap().size, 20);
        assert_eq!(pick(TRAY, 28).unwrap().size, 32);
        assert_eq!(pick(TRAY, 100).unwrap().size, 64);
        let img = pick(TRAY, 24).unwrap();
        assert_eq!(img.rgba.len(), 24 * 24 * 4);
    }

    #[test]
    fn the_stopped_icons_differ_where_they_should() {
        // The ring sits in the lower right corner; the upper left is the
        // same in both.
        let run = read(TRAY, 32).unwrap();
        let stop = read(TRAY_STOPPED, 32).unwrap();
        let px = |img: &Image, x: usize, y: usize| img.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4].to_vec();
        assert_eq!(px(&run, 4, 4), px(&stop, 4, 4));
        assert_ne!(
            (24..32).flat_map(|y| (24..32).map(move |x| (x, y))).map(|(x, y)| px(&run, x, y)).collect::<Vec<_>>(),
            (24..32).flat_map(|y| (24..32).map(move |x| (x, y))).map(|(x, y)| px(&stop, x, y)).collect::<Vec<_>>()
        );
        // The menu bar's template images are black, with alpha alone; the
        // stopped one is fainter.
        let on = read(MENUBAR, 44).unwrap();
        let off = read(MENUBAR_STOPPED, 44).unwrap();
        assert!(on.rgba.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]));
        let alpha = |img: &Image| img.rgba.chunks_exact(4).map(|p| u32::from(p[3])).sum::<u32>();
        assert!(alpha(&off) * 2 < alpha(&on) && alpha(&off) > 0);
    }

    #[test]
    fn a_broken_file_is_refused() {
        assert!(sizes(b"").is_err());
        assert!(read(&TRAY[..40], 16).is_err());
        assert!(read(TRAY, 17).is_err());
    }
}
