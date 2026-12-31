//! Saves the window as a picture, so that a program can look at it.
use crate::App;
use slint::{ComponentHandle, LogicalSize, Rgba8Pixel, SharedPixelBuffer, Timer, Weak};
use std::path::PathBuf;
use std::time::Duration;

/// The window on a screen of 3840 pixels at 200%, without the frame.
const SIZE: LogicalSize = LogicalSize::new(1820.0, 1000.0);

/// How often to look if the window has settled, and how many times at most.
const LOOK: Duration = Duration::from_millis(500);
const LOOKS: usize = 40;

/// Save it when it has settled, and end the program.
pub fn take(app: &App, file: PathBuf) {
    app.window().set_size(SIZE);
    // What has a height that isn't known at first moves a little in the beginning.
    look(app.as_weak(), file, vec![], LOOKS);
}

/// It has settled when two pictures in a row, taken a while apart, are the same.
fn look(app: Weak<App>, file: PathBuf, before: Vec<u8>, left: usize) {
    Timer::single_shot(LOOK, move || {
        let window = app.unwrap();
        // Wherever the mouse happens to be, nothing is drawn as pointed at.
        let _ = window
            .window()
            .dispatch_event_with_result(slint::platform::WindowEvent::PointerExited);
        let now = match window.window().take_snapshot() {
            Ok(picture) => bmp(&picture),
            Err(e) => fail(&e),
        };
        if now != before && left > 0 {
            return look(app, file, now, left - 1);
        }
        if let Err(e) = std::fs::write(&file, now) {
            fail(&e);
        }
        let _ = slint::quit_event_loop();
    });
}

fn fail(why: &dyn std::error::Error) -> ! {
    eprintln!("No picture: {why}");
    std::process::exit(1);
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
