//! Saves the window as a picture, so that a program can look at it.
use crate::App;
use slint::{ComponentHandle, LogicalSize, Rgba8Pixel, SharedPixelBuffer, Timer};
use std::path::PathBuf;
use std::time::Duration;

/// The window on a screen of 3840 pixels at 200%, without the frame.
const SIZE: LogicalSize = LogicalSize::new(1820.0, 1000.0);

/// Save it when it has been drawn, and end the program.
pub fn take(app: &App, file: PathBuf) {
    app.window().set_size(SIZE);
    let app = app.as_weak();
    // What has a height that isn't known at first moves a little in the beginning.
    Timer::single_shot(Duration::from_millis(1500), move || {
        let app = app.unwrap();
        // Wherever the mouse happens to be, nothing is drawn as pointed at.
        let _ = app
            .window()
            .dispatch_event_with_result(slint::platform::WindowEvent::PointerExited);
        let picture = app.window().take_snapshot();
        let saved = picture.map(|p| std::fs::write(&file, bmp(&p)));
        if !matches!(saved, Ok(Ok(()))) {
            eprintln!("No picture: {saved:?}");
            std::process::exit(1);
        }
        let _ = slint::quit_event_loop();
    });
}

/// The simplest kind of picture file, which needs no library.
fn bmp(picture: &SharedPixelBuffer<Rgba8Pixel>) -> Vec<u8> {
    const HEAD: u32 = 54;
    let (width, height) = (picture.width(), picture.height());
    let size = width * height * 4;
    let mut file = b"BM".to_vec();
    // Then its size, where the pixels begin, the size of the rest of the head, and one plane of 32 bits a pixel. A
    // negative height says that the top row comes first.
    for n in [
        HEAD + size,
        0,
        HEAD,
        40,
        width,
        height.wrapping_neg(),
        1 | 32 << 16,
    ] {
        file.extend(n.to_le_bytes());
    }
    file.resize(HEAD as usize, 0);
    let pixels = picture.as_slice().iter();
    file.extend(pixels.flat_map(|p| [p.b, p.g, p.r, 255]));
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_file() {
        let mut p = SharedPixelBuffer::<Rgba8Pixel>::new(2, 1);
        p.make_mut_slice()[0] = Rgba8Pixel::new(1, 2, 3, 0);
        let file = bmp(&p);
        assert_eq!(file.len(), 54 + 8);
        assert_eq!(file[2..6], 62u32.to_le_bytes());
        assert_eq!(file[54..58], [3, 2, 1, 255]);
    }
}
