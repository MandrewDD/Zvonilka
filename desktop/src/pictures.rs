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
#[derive(Default)]
pub struct Picker(Option<(Option<String>, JoinHandle<Picked>)>);
impl Picker {
    pub fn start(&mut self, peer: Option<String>, ctx: &Context) {
        if self.0.is_some() {
            return;
        }
        let profile = peer.is_none();
        let ctx = ctx.clone();
        self.0 = Some((
            peer,
            std::thread::spawn(move || {
                let result = (|| {
                    let Some(path) = choose(None) else {
                        return Ok(None);
                    };
                    let max = if profile {
                        16 * 1024 * 1024
                    } else {
                        photo::MAX
                    };
                    let err = "Не удалось открыть изображение";
                    let file = std::fs::File::open(path).map_err(|_| err)?;
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    file.take(max as u64 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| err)?;
                    if bytes.len() > max {
                        return Err(if profile {
                            "Аватарка до 16 МБ"
                        } else {
                            "Изображение до 4 МБ"
                        });
                    }
                    let img = decode(&bytes, false).ok_or("Нужен JPEG или PNG до 24 Мп")?;
                    let value = if profile {
                        portrait(img)
                    } else {
                        photo::prepare(&bytes)
                    };
                    Ok(Some(value.ok_or(err)?))
                })();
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
