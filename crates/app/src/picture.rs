//! Saves the window as a picture, so that a program can look at it.
use crate::App;
use slint::platform::WindowEvent;
use slint::{
    ComponentHandle, LogicalPosition, LogicalSize, Rgba8Pixel, SharedPixelBuffer, Timer, Weak,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

type Picture = SharedPixelBuffer<Rgba8Pixel>;

/// The window on a screen of 3840 pixels at 200%, without the frame.
const SIZE: LogicalSize = LogicalSize::new(1820.0, 1000.0);

/// How often to look if the window has settled, and for how long at most.
const LOOK: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(20);

/// The cursor in the message box goes on blinking. It has fewer pixels than this, and anything else that moves more.
const CURSOR: usize = 500;

/// Save it when it has settled, and end the program. `pointed` is how far the mouse is from the right and the top.
pub fn take(app: &App, file: PathBuf, pointed: Option<(f32, f32)>) {
    app.window().set_size(SIZE);
    // What has a height that isn't known at first moves a little in the beginning.
    look(app.as_weak(), file, pointed, None, Instant::now());
}

/// It has settled when two pictures in a row, taken a while apart, are the same but for the cursor.
fn look(
    app: Weak<App>,
    file: PathBuf,
    pointed: Option<(f32, f32)>,
    before: Option<Picture>,
    since: Instant,
) {
    Timer::single_shot(LOOK, move || {
        let window = app.unwrap();
        // Wherever the mouse happens to be, nothing else is drawn as pointed at.
        let width = window.window().size().width as f32 / window.window().scale_factor();
        let mouse = pointed.map_or(WindowEvent::PointerExited, |(right, y)| {
            let position = LogicalPosition::new(width - right, y);
            WindowEvent::PointerMoved { position }
        });
        let _ = window.window().dispatch_event_with_result(mouse);
        let now = match window.window().take_snapshot() {
            Ok(picture) => picture,
            Err(e) => fail(&e),
        };
        let settled = before.is_some_and(|b| differ(&now, &b) < CURSOR);
        if !settled && since.elapsed() < PATIENCE {
            return look(app, file, pointed, Some(now), since);
        }
        if let Err(e) = std::fs::write(&file, bmp(&now)) {
            fail(&e);
        }
        let _ = slint::quit_event_loop();
    });
}

/// How many pixels. Most rows are the same, and comparing those whole is fast in a debug build too.
fn differ(a: &Picture, b: &Picture) -> usize {
    if a.size() != b.size() {
        return usize::MAX;
    }
    let width = a.width().max(1) as usize;
    let rows = a.as_slice().chunks(width).zip(b.as_slice().chunks(width));
    rows.filter(|(a, b)| a != b)
        .map(|(a, b)| a.iter().zip(b).filter(|(a, b)| a != b).count())
        .sum()
}

fn fail(why: &dyn std::error::Error) -> ! {
    eprintln!("No picture: {why}");
    std::process::exit(1);
}

/// The simplest kind of picture file, which needs no library.
fn bmp(picture: &Picture) -> Vec<u8> {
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
    fn what_differs() {
        let a = Picture::new(3, 2);
        let mut b = a.clone();
        b.make_mut_slice()[4].r = 1;
        assert_eq!(differ(&a, &b), 1);
        assert!(differ(&a, &Picture::new(2, 3)) > CURSOR);
    }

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
