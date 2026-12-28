use crate::paint::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::*;
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};
use std::{io::Cursor, path::PathBuf, thread::JoinHandle};
use zvonilka_net::photo;

#[cfg(windows)]
fn choose(save: Option<&str>) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut path = [0u16; 32768];
    if let Some(ext) = save {
        for (p, c) in path
            .iter_mut()
            .zip(format!("Zvonilka.{ext}").encode_utf16())
        {
            *p = c
        }
    }
    let filter = "JPEG, PNG\0*.jpg;*.jpeg;*.png\0\0"
        .encode_utf16()
        .collect::<Vec<_>>();
    let mut dlg = OPENFILENAMEW::default();
    dlg.lStructSize = std::mem::size_of_val(&dlg) as u32;
    dlg.lpstrFilter = filter.as_ptr();
    dlg.lpstrFile = path.as_mut_ptr();
    dlg.nMaxFile = path.len() as _;
    dlg.Flags = OFN_NOCHANGEDIR
        | OFN_PATHMUSTEXIST
        | OFN_EXPLORER
        | if save.is_some() {
            OFN_OVERWRITEPROMPT
        } else {
            OFN_FILEMUSTEXIST
        };
    let ok = unsafe {
        if save.is_some() {
            GetSaveFileNameW(&mut dlg)
        } else {
            GetOpenFileNameW(&mut dlg)
        }
    };
    if ok == 0 {
        return None;
    }
    Some(OsString::from_wide(&path[..path.iter().position(|&x| x == 0)?]).into())
}
#[cfg(not(windows))]
fn choose(_: Option<&str>) -> Option<PathBuf> {
    None
}

fn decode(bytes: &[u8], profile: bool) -> Option<DynamicImage> {
    photo::format(bytes)?;
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = decoder.dimensions();
    let limit = if profile { 96 } else { 8192 };
    if w == 0
        || h == 0
        || w > limit
        || h > limit
        || w as u64 * h as u64 > 24_000_000
        || decoder.total_bytes() > 128 * 1024 * 1024
    {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}
fn portrait(img: DynamicImage) -> Option<String> {
    let edge = 96.min(img.width()).min(img.height());
    let square = img
        .resize_to_fill(edge, edge, FilterType::Triangle)
        .to_rgb8();
    for quality in [84, 72, 56, 40] {
        let mut jpg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, quality)
            .encode_image(&square)
            .ok()?;
        if jpg.len() <= 6144 {
            return Some(STANDARD.encode(jpg));
        }
    }
    None
}
type Picked = Result<Option<String>, &'static str>;
const TOO_BIG: &str = "Изображение до 4 МБ";
const BAD_IMAGE: &str = "Нужен JPEG или PNG до 24 Мп";
fn prepare(bytes: &[u8], profile: bool) -> Picked {
    if !profile && bytes.len() > photo::MAX {
        return Err(TOO_BIG);
    }
    let img = decode(bytes, false).ok_or(BAD_IMAGE)?;
    let value = if profile {
        portrait(img)
    } else {
        photo::prepare(bytes)
    };
    Ok(Some(value.ok_or("Не удалось подготовить картинку")?))
}
fn from_file(path: PathBuf, profile: bool) -> Picked {
    use std::io::Read;
    let max = if profile {
        16 * 1024 * 1024
    } else {
        photo::MAX
    };
    let err = "Не удалось открыть изображение";
    let file = std::fs::File::open(path).map_err(|_| err)?;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| err)?;
    if bytes.len() > max {
        return Err(if profile {
            "Аватарка до 16 МБ"
        } else {
            TOO_BIG
        });
    }
    prepare(&bytes, profile)
}
#[cfg(windows)]
fn dib_to_png(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    let err = "Не удалось прочитать снимок из буфера";
    let decoder = image::codecs::bmp::BmpDecoder::new_without_file_header(Cursor::new(bytes))
        .map_err(|_| err)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > 8192 || h > 8192 || u64::from(w) * u64::from(h) > 24_000_000 {
        return Err("Снимок слишком большой");
    }
    let img = DynamicImage::from_decoder(decoder).map_err(|_| err)?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| err)?;
    Ok(out.into_inner())
}
#[cfg(windows)]
fn clipboard_image(seq: u32) -> Picked {
    use clipboard_win::{Clipboard, formats::*, raw};
    let busy = "Буфер недоступен. Повторите вставку";
    let guard = Clipboard::new_attempts(10).map_err(|_| busy)?;
    if raw::seq_num().is_none_or(|s| s.get() != seq) {
        return Err("Содержимое буфера изменилось");
    }
    if raw::is_format_avail(CF_HDROP) {
        let mut files = Vec::new();
        raw::get_file_list_path(&mut files).map_err(|_| busy)?;
        drop(guard);
        if files.len() != 1 {
            return Err("Выберите одну картинку");
        }
        let path = files.pop().unwrap();
        if !path.is_file() {
            return Err(BAD_IMAGE);
        }
        return from_file(path, false);
    }
    for format in ["PNG", "image/png", "JFIF", "image/jpeg"]
        .iter()
        .filter_map(|s| raw::register_format(s).map(|f| f.get()))
    {
        if !raw::is_format_avail(format) {
            continue;
        }
        if raw::size(format).is_some_and(|n| n.get() > photo::MAX + 64) {
            return Err(TOO_BIG);
        }
        let mut bytes = Vec::new();
        if raw::get_vec(format, &mut bytes).is_ok() && photo::format(&bytes).is_some() {
            drop(guard);
            return prepare(&bytes, false);
        }
    }
    for format in [CF_DIBV5, CF_DIB] {
        if !raw::is_format_avail(format) {
            continue;
        }
        if raw::size(format).is_none_or(|n| n.get() > 100_000_000) {
            return Err("Снимок слишком большой");
        }
        let mut bytes = Vec::new();
        if raw::get_vec(format, &mut bytes).is_ok() {
            drop(guard);
            let png = dib_to_png(&bytes)?;
            if png.len() > photo::MAX {
                return Err(TOO_BIG);
            }
            return photo::prepare(&png).map(Some).ok_or(busy);
        }
    }
    Err("В буфере нет картинки")
}
#[derive(Default)]
pub struct Picker(Option<(Option<String>, JoinHandle<Picked>)>);
impl Picker {
    pub fn start(&mut self, peer: Option<String>, ctx: &Context) {
        let profile = peer.is_none();
        self.run(peer, ctx, move || match choose(None) {
            Some(path) => from_file(path, profile),
            None => Ok(None),
        });
    }
    #[cfg(windows)]
    pub fn paste(&mut self, peer: &str, ctx: &Context, seq: u32) -> bool {
        use clipboard_win::{formats::*, raw};
        let supported = [CF_HDROP, CF_DIBV5, CF_DIB]
            .into_iter()
            .any(raw::is_format_avail)
            || ["PNG", "image/png", "JFIF", "image/jpeg"]
                .iter()
                .any(|s| raw::register_format(s).is_some_and(|f| raw::is_format_avail(f.get())));
        if !supported || seq == 0 || self.0.is_some() {
            return false;
        }
        self.run(Some(peer.into()), ctx, move || clipboard_image(seq));
        true
    }
    fn run(
        &mut self,
        peer: Option<String>,
        ctx: &Context,
        task: impl FnOnce() -> Picked + Send + 'static,
    ) {
        if self.0.is_some() {
            return;
        }
        let ctx = ctx.clone();
        self.0 = Some((
            peer,
            std::thread::spawn(move || {
                let result = task();
                ctx.request_repaint();
                result
            }),
        ))
    }
    pub fn poll(&mut self, ctx: &Context) -> Option<(Option<String>, Picked)> {
        let (_, job) = self.0.as_ref()?;
        if !job.is_finished() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return None;
        }
        let (peer, job) = self.0.take()?;
        Some((
            peer,
            job.join().unwrap_or(Err("Не удалось открыть изображение")),
        ))
    }
}
#[derive(Clone, Default)]
struct Cache {
    ready: std::collections::VecDeque<(Id, Option<TextureHandle>)>,
    loading: bool,
}
fn render(ctx: &Context, key: &str, edge: u32, profile: bool) -> Option<TextureHandle> {
    let bytes = if profile {
        STANDARD.decode(key).ok()?
    } else {
        photo::read(key)?
    };
    let img = decode(&bytes, profile)?;
    let img = if img.width().max(img.height()) > edge {
        img.thumbnail(edge, edge)
    } else {
        img
    }
    .into_rgba8();
    let color = ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    Some(ctx.load_texture("Звонилка", color, TextureOptions::LINEAR))
}
// Decode one full-size file at a time outside the audio and UI loops.
// Bound GPU memory separately for icons, message previews and the viewer.
fn texture(ui: &Ui, key: &str, edge: u32, profile: bool) -> Result<Option<TextureHandle>, ()> {
    let cache = Id::new(("picture-cache", edge));
    let id = Id::new(("picture", key));
    let ctx = ui.ctx().clone();
    let found = ctx.data_mut(|d| {
        let c = d.get_temp_mut_or_default::<Cache>(cache);
        if let Some(pos) = c.ready.iter().position(|(i, _)| *i == id) {
            let pair = c.ready.remove(pos).unwrap();
            let pic = pair.1.clone();
            c.ready.push_front(pair);
            return Some(Ok(pic));
        }
        if c.loading {
            return Some(Err(()));
        }
        c.loading = true;
        None
    });
    if let Some(found) = found {
        return found;
    }
    let key = key.to_owned();
    let load = move || {
        let pic = render(&ctx, &key, edge, profile);
        ctx.data_mut(|d| {
            let c = d.get_temp_mut_or_default::<Cache>(cache);
            c.loading = false;
            c.ready.push_front((id, pic.clone()));
            c.ready.truncate(if profile {
                256
            } else if edge > 480 {
                1
            } else {
                24
            });
        });
        ctx.request_repaint();
        pic
    };
    if profile {
        Ok(load())
    } else {
        std::thread::spawn(load);
        Err(())
    }
}
pub fn avatar(ui: &Ui, data: Option<&String>, i: usize, x: f32, y: f32, size: f32) {
    if let Some(pic) = data.and_then(|s| texture(ui, s, 96, true).ok().flatten()) {
        ui.painter().image(
            pic.id(),
            rect(x, y - size / 2., size, size),
            rect(0., 0., 1., 1.),
            Color32::WHITE,
        );
    } else {
        crate::ui::avatar(ui, i, x, y, size / 10.)
    }
}
pub fn thumbnail(ui: &Ui, area: Rect, handle: &str) -> bool {
    if !ui.is_rect_visible(area) {
        return false;
    }
    let Ok(loaded) = texture(ui, handle, 480, false) else {
        return false;
    };
    let Some(pic) = loaded else {
        center(ui, area, "Нет изображения", SMALL, false, DIM);
        return false;
    };
    let mut size = pic.size_vec2();
    size *= (area.width() / size.x).min(area.height() / size.y).min(1.);
    let r = Rect::from_center_size(area.center(), size);
    ui.painter()
        .image(pic.id(), r, rect(0., 0., 1., 1.), Color32::WHITE);
    hit(ui, ("show", handle), r)
        .on_hover_text("Открыть изображение")
        .clicked()
}
pub fn viewer(ctx: &Context, handle: &str) -> bool {
    let mut close = false;
    let modal = Modal::new(Id::new("photo-viewer")).show(ctx, |ui| {
        let Ok(loaded) = texture(ui, handle, 2048, false) else {
            ui.spinner();
            return;
        };
        if let Some(pic) = loaded {
            let size = pic.size_vec2();
            let space = ctx.screen_rect().size() - vec2(64., 108.);
            let scale = (space.x / size.x).min(space.y / size.y).min(1.);
            close |= ui
                .add(Image::new((pic.id(), size * scale)).sense(Sense::click()))
                .clicked();
            ui.horizontal(|ui| {
                if ui.button("Сохранить оригинал").clicked()
                    && let Some(bytes) = photo::read(handle)
                    && let Some(path) = choose(photo::format(&bytes))
                {
                    if std::fs::write(path, bytes).is_err() {
                        ui.label("Ошибка сохранения");
                    }
                }
                close |= ui.button("Закрыть").clicked();
            });
        } else {
            close = true
        }
    });
    close || modal.should_close()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_file_preserves_original() {
        let root = std::env::temp_dir().join(format!("zv-picture-test-{}", std::process::id()));
        photo::init(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        for (ext, format) in [
            ("png", image::ImageFormat::Png),
            ("jpg", image::ImageFormat::Jpeg),
        ] {
            let path = root.join(format!("пример.{ext}"));
            let mut encoded = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(120, 93)
                .write_to(&mut encoded, format)
                .unwrap();
            std::fs::write(&path, encoded.get_ref()).unwrap();
            let key = from_file(path.clone(), false).unwrap().unwrap();
            assert_eq!(photo::read(&key).unwrap(), *encoded.get_ref());
            photo::remove(&key);
            std::fs::remove_file(path).unwrap();
        }
    }
    #[test]
    #[cfg(windows)]
    fn screenshot_roundtrip() {
        let mut bmp = Cursor::new(Vec::new());
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(57, 32, |x, y| {
            image::Rgb([x as u8, y as u8, 200])
        }));
        image.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let png = dib_to_png(&bmp.get_ref()[14..]).unwrap();
        assert_eq!(image.to_rgb8(), decode(&png, false).unwrap().to_rgb8());
        assert!(dib_to_png(b"no image").is_err());
        assert!(prepare(&vec![0; photo::MAX + 1], false).is_err());
    }
    #[test]
    fn compress_profile_and_reject_non_images() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(840, 320, |x, y| {
            image::Rgb([x as u8, y as u8, (x * y) as u8])
        }));
        let encoded = portrait(img).unwrap();
        assert!(encoded.len() <= 8192);
        let bytes = STANDARD.decode(encoded).unwrap();
        let thumb = decode(&bytes, true).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (96, 96));
        assert!(decode(b"not a picture", false).is_none());
    }
}
