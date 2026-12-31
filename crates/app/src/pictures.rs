//! Pictures from the clipboard, and the small copies that the window shows. `pictures.rs` in core says where they are.
use arboard::{Clipboard, ImageData};
use hub_core::pictures::{folder, small, type_of};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::fs::File;
use std::io::{BufWriter, Cursor};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The largest that one is drawn, at 200%.
const SMALL: (u32, u32) = (528, 352);
/// A file of more bytes than this is left alone. Claude gets them smaller in any case.
const MOST: u64 = 20 * 1024 * 1024;

/// What was on the clipboard.
pub enum Found {
    Files(Vec<PathBuf>),
    Pixels(ImageData<'static>),
    /// There is one, but it can't be had. This is why.
    Unreadable(String),
}

/// `None` when there is no picture, or also text. Excel and others copy a picture of the text along with it.
pub fn on_clipboard() -> Option<Found> {
    let mut clipboard = Clipboard::new().ok()?;
    let files = clipboard.get().file_list().unwrap_or_default();
    let files: Vec<PathBuf> = files.into_iter().filter(|f| is_picture(f)).collect();
    if !files.is_empty() {
        return Some(Found::Files(files));
    }
    if clipboard.get_text().is_ok_and(|t| !t.is_empty()) {
        return None;
    }
    match clipboard.get_image() {
        Ok(p) => Some(Found::Pixels(p)),
        Err(arboard::Error::ContentNotAvailable) => None,
        Err(e) => Some(Found::Unreadable(e.to_string())),
    }
}

fn is_picture(file: &Path) -> bool {
    ImageFormat::from_path(file).is_ok_and(|f| f.reading_enabled())
}

impl Found {
    /// The names of the pictures, and what went wrong with the rest in words for the person.
    pub fn save(self) -> (Vec<String>, Option<String>) {
        self.save_in(&folder())
    }

    fn save_in(self, folder: &Path) -> (Vec<String>, Option<String>) {
        let (mut names, mut problem) = (vec![], None);
        if let Err(e) = std::fs::create_dir_all(folder) {
            return (names, Some(format!("The picture could not be saved: {e}")));
        }
        let mut note = |saved: Result<String, String>| match saved {
            Ok(name) => names.push(name),
            Err(e) => problem = Some(e),
        };
        match self {
            Found::Pixels(p) => note(save_pixels(p, folder)),
            Found::Unreadable(e) => note(Err(format!("The picture could not be pasted: {e}"))),
            Found::Files(files) => {
                for f in files {
                    let name = f.file_name().unwrap_or_default().to_string_lossy();
                    note(save_file(&f, folder).map_err(|e| format!("{name} was not added. {e}")));
                }
            }
        }
        (names, problem)
    }
}

fn save_pixels(p: ImageData, folder: &Path) -> Result<String, String> {
    let (width, height) = (p.width as u32, p.height as u32);
    let whole = RgbaImage::from_raw(width, height, p.bytes.into_owned());
    let whole = whole.ok_or("The picture on the clipboard could not be read.")?;
    let whole = DynamicImage::from(whole);
    // Some programs leave out how solid it is, which would make all of it invisible.
    let alpha = |wanted: u8| {
        whole
            .as_rgba8()
            .is_some_and(|p| p.pixels().all(|p| p[3] == wanted))
    };
    let whole = match alpha(0) || alpha(255) {
        true => whole.to_rgb8().into(),
        false => whole,
    };
    let name = new_name("png");
    let saved = write_png(&whole, &folder.join(&name));
    saved.and_then(|()| save_small(&whole, folder, &name))?;
    Ok(name)
}

/// The file as it is, so that nothing is lost and a photo doesn't grow.
fn save_file(file: &Path, folder: &Path) -> Result<String, String> {
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > MOST {
        return Err("It is larger than 20 MB.".into());
    }
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let unreadable = |_| "It could not be read as a picture.".to_string();
    let reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format();
    let reader = reader.map_err(|e| e.to_string())?;
    let format = reader.format();
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    // A phone writes down how it was held instead of turning the picture.
    let turned = decoder.orientation().map_err(unreadable)?;
    let mut whole = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    whole.apply_orientation(turned);
    let ending = match format {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpg",
        Some(ImageFormat::Gif) => "gif",
        Some(ImageFormat::WebP) => "webp",
        // Claude doesn't take the others.
        _ => "",
    };
    let name = new_name(if ending.is_empty() { "png" } else { ending });
    let to = folder.join(&name);
    match ending {
        "" => write_png(&whole, &to)?,
        _ => std::fs::write(to, &bytes).map_err(|e| e.to_string())?,
    }
    save_small(&whole, folder, &name)?;
    Ok(name)
}

fn new_name(ending: &str) -> String {
    format!("{}.{ending}", Uuid::new_v4())
}

fn save_small(whole: &DynamicImage, folder: &Path, name: &str) -> Result<(), String> {
    let (width, height) = SMALL;
    let to = folder.join(small(name));
    if whole.width() <= width && whole.height() <= height {
        return write_png(whole, &to);
    }
    // At least one pixel each way, also of a long line.
    write_png(&whole.thumbnail(width, height), &to)
}

/// Quickly rather than as small as can be: a screenshot is large, and the person waits.
fn write_png(picture: &DynamicImage, to: &Path) -> Result<(), String> {
    let file = File::create(to).map_err(|e| format!("The picture could not be saved: {e}"))?;
    let to = BufWriter::new(file);
    let encoder = PngEncoder::new_with_quality(to, CompressionType::Fast, FilterType::Adaptive);
    let written = picture.write_with_encoder(encoder);
    written.map_err(|e| format!("The picture could not be saved: {e}"))
}

/// What the window shows of a picture. Empty if it is gone.
pub fn load_small(name: &str) -> Image {
    if type_of(name).is_none() {
        return Image::default();
    }
    let Ok(picture) = image::open(folder().join(small(name))) else {
        return Image::default();
    };
    let picture = picture.into_rgba8();
    let (width, height) = picture.dimensions();
    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&picture, width, height);
    Image::from_rgba8(pixels)
}

/// Remove one that was never sent.
pub fn delete(name: &str) {
    if type_of(name).is_some() {
        let _ = std::fs::remove_file(folder().join(name));
        let _ = std::fs::remove_file(folder().join(small(name)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("pictures-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_screenshot_is_kept_whole_and_small() {
        let folder = scratch();
        let (width, height) = (1600, 900);
        // Without how solid it is, as some programs leave it.
        let bytes = [10, 20, 30, 0].repeat(width * height).into();
        let found = Found::Pixels(ImageData {
            width,
            height,
            bytes,
        });
        let (names, problem) = found.save_in(&folder);
        assert_eq!((names.len(), problem), (1, None));
        assert_eq!(type_of(&names[0]), Some("image/png"));
        let whole = image::open(folder.join(&names[0])).unwrap();
        assert_eq!((whole.width(), whole.height()), (1600, 900));
        assert_eq!(whole.to_rgba8().get_pixel(5, 5).0, [10, 20, 30, 255]);
        let small = image::open(folder.join(small(&names[0]))).unwrap();
        assert_eq!((small.width(), small.height()), (528, 297));
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// It takes the place of what is on the clipboard, so only where nobody is at work.
    #[test]
    #[cfg(windows)]
    fn windows_clipboard_gives_pictures_files_and_text() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let folder = scratch();
        let mut clipboard = Clipboard::new().unwrap();
        let bytes = [[200, 0, 0, 255], [0, 0, 200, 255]].concat();
        let picture = ImageData {
            width: 2,
            height: 1,
            bytes: bytes.clone().into(),
        };
        clipboard.set_image(picture).unwrap();
        let (names, problem) = on_clipboard().expect("a picture").save_in(&folder);
        assert_eq!(problem, None);
        let whole = image::open(folder.join(&names[0])).unwrap().to_rgba8();
        assert_eq!(whole.into_raw(), bytes);

        clipboard
            .set()
            .file_list(&[folder.join(&names[0])])
            .unwrap();
        assert!(matches!(on_clipboard(), Some(Found::Files(f)) if f.len() == 1));
        clipboard.set_text("text").unwrap();
        assert!(on_clipboard().is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn files_are_kept_as_they_are_or_told_about() {
        let folder = scratch();
        let to = folder.join("saved");
        let picture = DynamicImage::new_rgb8(40, 30);
        let all = ["a.jpg", "b.bmp", "c.png"].map(|n| folder.join(n));
        picture.save(&all[0]).unwrap();
        picture.save(&all[1]).unwrap();
        std::fs::write(&all[2], "not a picture").unwrap();
        assert!(all.iter().all(|f| is_picture(f)) && !is_picture(Path::new("a.txt")));
        let (names, problem) = Found::Files(all.to_vec()).save_in(&to);
        let types: Vec<_> = names.iter().map(|n| type_of(n).unwrap()).collect();
        assert_eq!(types, ["image/jpeg", "image/png"]);
        let same = std::fs::read(&all[0]).unwrap() == std::fs::read(to.join(&names[0])).unwrap();
        assert!(same);
        assert!(problem.unwrap().starts_with("c.png was not added."));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
