//! Captura de pantalla/ventana X11.
//!
//! X11 no necesita xdg-desktop-portal para leer el contenido de la sesión del
//! usuario. Este backend usa `x11rb` (sin exponer FFI al crate principal), copia
//! el resultado de `GetImage` a CPU y lo convierte a NV12. Es el equivalente
//! funcional del primer backend PipeWire: correcto para validación y como
//! fallback, pendiente de sustituir por DMA-BUF/Vulkan en el camino zero-copy.

#[path = "x11_text.rs"]
mod text;

use crate::cv::{BufferPool, ColorMatrix, PIXEL_FORMAT_NV12_VIDEO_RANGE, PixelBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as XfixesConnectionExt;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, ImageOrder, MapState, Visualtype, Window};
use x11rb::protocol::{randr, xfixes, xproto};
use x11rb::rust_connection::RustConnection;

#[derive(Clone, Debug, PartialEq)]
pub struct X11Display {
    /// CRTC de RandR, o 0 para la raíz completa cuando RandR no está disponible.
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct X11Window {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum X11Target {
    Display(u32),
    Window(u32),
}

pub struct X11Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl X11Capture {
    pub fn start(target: X11Target, cursor: bool, fps: u32, on_frame: impl Fn(PixelBuffer) + Send + 'static) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = std::thread::Builder::new()
            .name("midulive-x11-capture".into())
            .spawn(move || {
                if let Err(error) = run_capture(stop_thread, target, cursor, fps, on_frame) {
                    log::warn!("Captura X11: {error}");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stop, thread: Some(thread) })
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn connect() -> Result<(RustConnection, usize), String> {
    x11rb::connect(None).map_err(|e| format!("no se pudo conectar a X11 ({e})"))
}

pub fn displays() -> Result<Vec<X11Display>, String> {
    let (conn, screen_num) = connect()?;
    displays_on(&conn, screen_num)
}

pub fn windows() -> Result<Vec<X11Window>, String> {
    let (conn, screen_num) = connect()?;
    windows_on(&conn, screen_num)
}

fn screen<'a>(conn: &'a RustConnection, screen_num: usize) -> Result<&'a xproto::Screen, String> {
    conn.setup().roots.get(screen_num).ok_or_else(|| "X11 no devolvió la pantalla raíz".to_string())
}

// Several RandR outputs can mirror a single CRTC. Keep one capture target,
// but preserve the server-designated primary connector regardless of order.
fn retain_cloned_output(
    displays: &mut [X11Display],
    crtc: u32,
    name: &str,
    primary: bool,
) -> bool {
    let Some(display) = displays.iter_mut().find(|display| display.id == crtc) else {
        return false;
    };
    if primary {
        display.primary = true;
        if !name.is_empty() {
            display.name = name.to_string();
        }
    }
    true
}

// RandR separates the last change timestamp from the configuration generation.
fn randr_config_epoch(resources: &randr::GetScreenResourcesCurrentReply) -> u32 {
    resources.config_timestamp
}

fn require_current_randr(status: randr::SetConfig) -> Result<(), String> {
    if status == randr::SetConfig::SUCCESS {
        Ok(())
    } else {
        Err(format!("RandR no confirmó la configuración de pantallas ({status:?}); vuelve a seleccionarla"))
    }
}

fn displays_on(conn: &RustConnection, screen_num: usize) -> Result<Vec<X11Display>, String> {
    let screen = screen(conn, screen_num)?;
    let fallback = || X11Display {
        id: 0,
        name: "Pantalla X11".to_string(),
        x: 0,
        y: 0,
        width: u32::from(screen.width_in_pixels),
        height: u32::from(screen.height_in_pixels),
        primary: true,
    };
    if conn.extension_information(randr::X11_EXTENSION_NAME).ok().flatten().is_none() {
        return Ok(vec![fallback()]);
    }
    let resources = conn
        .randr_get_screen_resources_current(screen.root)
        .map_err(|e| format!("RandR no aceptó la consulta ({e})"))?
        .reply()
        .map_err(|e| format!("RandR no devolvió recursos ({e})"))?;
    let config_epoch = randr_config_epoch(&resources);
    let primary_output = conn.randr_get_output_primary(screen.root).ok().and_then(|cookie| cookie.reply().ok()).map(|reply| reply.output);
    let mut displays = Vec::new();
    for output in resources.outputs {
        let Some(info) = conn.randr_get_output_info(output, config_epoch).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        require_current_randr(info.status)?;
        if info.crtc == 0 {
            continue;
        }
        let decoded = String::from_utf8_lossy(&info.name);
        let name = decoded.trim();
        let primary = primary_output == Some(output);
        if retain_cloned_output(&mut displays, info.crtc, name, primary) {
            continue;
        }
        let Some(crtc) = conn.randr_get_crtc_info(info.crtc, config_epoch).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        require_current_randr(crtc.status)?;
        if crtc.width < 2 || crtc.height < 2 {
            continue;
        }
        displays.push(X11Display {
            id: info.crtc,
            name: if name.is_empty() { format!("Salida {}", info.crtc) } else { name.to_string() },
            x: i32::from(crtc.x),
            y: i32::from(crtc.y),
            width: u32::from(crtc.width),
            height: u32::from(crtc.height),
            primary,
        });
    }
    if displays.is_empty() {
        displays.push(fallback());
    } else if !displays.iter().any(|display| display.primary) {
        displays[0].primary = true;
    }
    Ok(displays)
}

fn intern(conn: &RustConnection, name: &[u8]) -> Result<u32, String> {
    conn.intern_atom(false, name)
        .map_err(|e| format!("no se pudo enviar InternAtom para {} ({e})", String::from_utf8_lossy(name)))?
        .reply()
        .map(|reply| reply.atom)
        .map_err(|e| format!("no se pudo internar {} ({e})", String::from_utf8_lossy(name)))
}

fn property_text(conn: &RustConnection, window: Window, property: u32, type_: u32) -> Option<String> {
    let reply = conn.get_property(false, window, property, type_, 0, 4096).ok()?.reply().ok()?;
    text::decode_title(
        &reply.value,
        reply.format,
        reply.bytes_after,
        reply.type_ == type_,
        type_ == u32::from(AtomEnum::STRING),
    )
}

fn wm_class(conn: &RustConnection, window: Window) -> Option<String> {
    let reply = conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 4096).ok()?.reply().ok()?;
    let mut parts = reply.value.split(|byte| *byte == 0).filter(|part| !part.is_empty());
    let class = parts.next_back().or_else(|| parts.next())?;
    let text = String::from_utf8_lossy(class).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn managed_window_ids(reply: &xproto::GetPropertyReply, root: Window) -> Option<Vec<Window>> {
    if reply.type_ != u32::from(AtomEnum::WINDOW) || reply.bytes_after != 0
        || reply.value.len() != usize::try_from(reply.value_len).ok()?.checked_mul(4)?
    {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    Some(reply.value32()?.filter(|id| *id != 0 && *id != root && seen.insert(*id)).collect())
}

fn managed_windows(conn: &RustConnection, root: Window) -> Option<Vec<Window>> {
    let atom = conn.intern_atom(true, b"_NET_CLIENT_LIST").ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let reply = conn.get_property(false, root, atom, AtomEnum::WINDOW, 0, 4096).ok()?.reply().ok()?;
    managed_window_ids(&reply, root)
}

fn root_children(conn: &RustConnection, root: Window) -> Result<Vec<Window>, String> {
    conn.query_tree(root)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.children)
        .ok_or_else(|| "no se pudo enumerar ventanas X11".to_string())
}

fn windows_on(conn: &RustConnection, screen_num: usize) -> Result<Vec<X11Window>, String> {
    let screen = screen(conn, screen_num)?;
    let candidates = match managed_windows(conn, screen.root) {
        Some(windows) => windows,
        None => root_children(conn, screen.root)?,
    };
    let net_wm_name = intern(conn, b"_NET_WM_NAME")?;
    let utf8 = intern(conn, b"UTF8_STRING")?;
    let mut windows = Vec::new();
    for window in candidates {
        let Some(attrs) = conn.get_window_attributes(window).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        if attrs.map_state != MapState::VIEWABLE || attrs.override_redirect {
            continue;
        }
        let Some(geometry) = conn.get_geometry(window).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        if geometry.width < 2 || geometry.height < 2 {
            continue;
        }
        let title = property_text(conn, window, net_wm_name, utf8)
            .or_else(|| property_text(conn, window, AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()))
            .unwrap_or_else(|| format!("Ventana {window}"));
        let app = wm_class(conn, window).unwrap_or_default();
        windows.push(X11Window {
            id: window,
            title,
            app,
            width: u32::from(geometry.width),
            height: u32::from(geometry.height),
        });
    }
    Ok(windows)
}

fn run_capture(stop: Arc<AtomicBool>, target: X11Target, cursor: bool, fps: u32, on_frame: impl Fn(PixelBuffer) + Send + 'static) -> Result<(), String> {
    let (conn, screen_num) = connect()?;
    let frame_time = Duration::from_secs_f64(1.0 / fps.clamp(1, 60) as f64);
    let mut pool: Option<BufferPool> = None;
    while !stop.load(Ordering::Acquire) {
        let start = Instant::now();
        match grab_frame(&conn, screen_num, target, cursor, &mut pool) {
            Ok(Some(frame)) => on_frame(frame),
            Ok(None) => {}
            Err(error) => return Err(error),
        }
        let elapsed = start.elapsed();
        if elapsed < frame_time {
            std::thread::sleep(frame_time - elapsed);
        }
    }
    Ok(())
}

fn window_cursor_origin(reply: Option<xproto::TranslateCoordinatesReply>) -> Option<(i32, i32)> {
    let reply = reply.filter(|reply| reply.same_screen)?;
    Some((i32::from(reply.dst_x), i32::from(reply.dst_y)))
}

fn grab_frame(conn: &RustConnection, screen_num: usize, target: X11Target, cursor: bool, pool: &mut Option<BufferPool>) -> Result<Option<PixelBuffer>, String> {
    let screen = screen(conn, screen_num)?;
    let (drawable, x, y, width, height, cursor_origin) = match target {
        X11Target::Display(id) => {
            let display = displays_on(conn, screen_num)?.into_iter().find(|display| display.id == id);
            let Some(display) = display else { return Err(format!("la salida X11 {id} ya no existe")); };
            (screen.root, display.x, display.y, display.width, display.height, cursor.then_some((display.x, display.y)))
        }
        X11Target::Window(window) => {
            let Some(geometry) = conn.get_geometry(window).ok().and_then(|cookie| cookie.reply().ok()) else {
                return Err(format!("la ventana X11 {window} no existe"));
            };
            // A failed or cross-screen translation cannot locate a cursor
            // relative to this window. Keep the frame but omit the overlay.
            let origin = if cursor {
                window_cursor_origin(conn
                    .translate_coordinates(window, screen.root, 0, 0)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok()))
            } else {
                None
            };
            (window, 0, 0, u32::from(geometry.width), u32::from(geometry.height), origin)
        }
    };
    if width < 2 || height < 2 {
        return Ok(None);
    }
    // NV12 4:2:0 necesita dimensiones pares; se recorta el último píxel impar.
    let width = width & !1;
    let height = height & !1;
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err("la región X11 supera el máximo de GetImage".into());
    }
    let image = xproto::get_image(
        conn,
        ImageFormat::Z_PIXMAP,
        drawable,
        x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        width as u16,
        height as u16,
        !0,
    )
    .map_err(|e| format!("no se pudo enviar GetImage ({e})"))?
    .reply()
    .map_err(|e| format!("GetImage falló ({e})"))?;
    if !matches!(image.depth, 24 | 32) {
        return Err(format!("profundidad X11 {} no soportada", image.depth));
    }
    let visual = visual(conn, screen_num, image.visual).ok_or_else(|| format!("visual X11 {} no encontrado", image.visual))?;
    if pool.as_ref().is_none_or(|pool| pool.width != width || pool.height != height) {
        *pool = BufferPool::new(width, height, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601);
    }
    let Some(pool) = pool.as_ref() else { return Ok(None) };
    let mut pixels = image.data;
    let little = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
    let standard_bgr = little
        && visual.red_mask == 0xff0000
        && visual.green_mask == 0xff00
        && visual.blue_mask == 0xff;
    if standard_bgr && let Some((root_x, root_y)) = cursor_origin {
        let image_stride = pixels.len() / height as usize;
        overlay_cursor(conn, &mut pixels, width as usize, height as usize, image_stride, root_x, root_y);
    }
    convert_zpixmap(little, &pixels, visual, width as usize, height as usize, pool)
}

fn visual(conn: &RustConnection, screen_num: usize, id: u32) -> Option<Visualtype> {
    let screen = conn.setup().roots.get(screen_num)?;
    screen.allowed_depths.iter().flat_map(|depth| depth.visuals.iter()).find(|visual| visual.visual_id == id).cloned()
}

fn pixel(data: &[u8], little_endian: bool) -> u32 {
    let bytes = [data[0], data[1], data[2], data[3]];
    if little_endian { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) }
}

fn channel(pixel: u32, mask: u32) -> f32 {
    if mask == 0 {
        return 0.0;
    }
    let shift = mask.trailing_zeros();
    let bits = mask.count_ones();
    let max = (1u32 << bits.min(31)) - 1;
    let value = (pixel & mask) >> shift;
    value as f32 * 255.0 / max.max(1) as f32
}

fn overlay_cursor(
    conn: &RustConnection,
    pixels: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
    root_x: i32,
    root_y: i32,
) {
    if conn.extension_information(xfixes::X11_EXTENSION_NAME).ok().flatten().is_none() {
        return;
    }
    let Some(cursor) = conn.xfixes_get_cursor_image().ok().and_then(|cookie| cookie.reply().ok()) else {
        return;
    };
    if cursor.width == 0 || cursor.height == 0 || cursor.cursor_image.len() < usize::from(cursor.width) * usize::from(cursor.height) {
        return;
    }
    if stride < width * 4 || pixels.len() < stride * height {
        return;
    }
    let left = i32::from(cursor.x) - i32::from(cursor.xhot) - root_x;
    let top = i32::from(cursor.y) - i32::from(cursor.yhot) - root_y;
    blend_cursor_image(
        &cursor.cursor_image,
        usize::from(cursor.width),
        usize::from(cursor.height),
        left,
        top,
        pixels,
        width,
        height,
        stride,
    );
}

fn blend_cursor_image(
    cursor_image: &[u32],
    cursor_width: usize,
    cursor_height: usize,
    left: i32,
    top: i32,
    pixels: &mut [u8],
    width: usize,
    height: usize,
    stride: usize,
) {
    if cursor_width == 0
        || cursor_height == 0
        || cursor_image.len() < cursor_width * cursor_height
        || stride < width * 4
        || pixels.len() < stride * height
    {
        return;
    }
    for cy in 0..cursor_height {
        let dst_y = top + cy as i32;
        if dst_y < 0 || dst_y >= height as i32 {
            continue;
        }
        for cx in 0..cursor_width {
            let dst_x = left + cx as i32;
            if dst_x < 0 || dst_x >= width as i32 {
                continue;
            }
            let argb = cursor_image[cy * cursor_width + cx];
            let alpha = ((argb >> 24) & 255) as u32;
            if alpha == 0 {
                continue;
            }
            let (sr, sg, sb) = (((argb >> 16) & 255) as u32, ((argb >> 8) & 255) as u32, (argb & 255) as u32);
            let offset = dst_y as usize * stride + dst_x as usize * 4;
            if alpha == 255 {
                pixels[offset] = sb as u8;
                pixels[offset + 1] = sg as u8;
                pixels[offset + 2] = sr as u8;
            } else {
                let inv = 255 - alpha;
                // GetCursorImage (XFixes): the ARGB channels already include alpha.
                // Source-over applies the remaining opacity only to the background.
                let blend = |src: u32, dst: u8| {
                    (src + (u32::from(dst) * inv + 127) / 255).min(255) as u8
                };
                pixels[offset] = blend(sb, pixels[offset]);
                pixels[offset + 1] = blend(sg, pixels[offset + 1]);
                pixels[offset + 2] = blend(sr, pixels[offset + 2]);
            }
        }
    }
}

fn bt601_y(r: u8, g: u8, b: u8) -> u8 {
    // BT.601 vídeo-range, coeficientes enteros equivalentes a 219/255·RGB + 16.
    (((66 * r as u32 + 129 * g as u32 + 25 * b as u32 + 128) >> 8) + 16) as u8
}

fn bt601_cb(r: u8, g: u8, b: u8) -> u8 {
    let value = (-152 * r as i32 - 298 * g as i32 + 450 * b as i32 + 512) >> 10;
    (value + 128).clamp(16, 240) as u8
}

fn bt601_cr(r: u8, g: u8, b: u8) -> u8 {
    let value = (450 * r as i32 - 377 * g as i32 - 73 * b as i32 + 512) >> 10;
    (value + 128).clamp(16, 240) as u8
}

fn convert_zpixmap(
    little: bool,
    src: &[u8],
    visual: Visualtype,
    width: usize,
    height: usize,
    pool: &BufferPool,
) -> Result<Option<PixelBuffer>, String> {
    if width < 2 || height < 2 {
        return Ok(None);
    }
    let stride = src.len() / height;
    if stride < width * 4 {
        return Err(format!("GetImage devolvió {} bytes por fila para {width} píxeles", stride));
    }
    // X11 true-color habitual: memoria B,G,R,X y máscaras 8+8+8. En ese caso
    // evitamos completamente la extracción genérica por máscaras en cada píxel.
    let direct_bgr = little
        && visual.red_mask == 0xff0000
        && visual.green_mask == 0xff00
        && visual.blue_mask == 0xff;
    let mut out = pool.next_mut().ok_or_else(|| "no se pudo asignar el frame NV12".to_string())?;
    {
        let mut lock = out.lock().ok_or_else(|| "no se pudo bloquear el frame NV12".to_string())?;
        let (y_plane, uv_plane) = lock
            .two_planes_mut()
            .ok_or_else(|| "frame NV12 sin planos Y/UV".to_string())?;
        let rgb = |px: &[u8]| {
            if direct_bgr {
                (px[2], px[1], px[0])
            } else {
                let value = pixel(px, little);
                (
                    channel(value, visual.red_mask) as u8,
                    channel(value, visual.green_mask) as u8,
                    channel(value, visual.blue_mask) as u8,
                )
            }
        };
        for y in (0..height).step_by(2) {
            let row0 = &src[y * stride..y * stride + width * 4];
            let row1 = &src[(y + 1) * stride..(y + 1) * stride + width * 4];
            let luma = &mut y_plane.data[y * y_plane.stride..(y + 2) * y_plane.stride];
            let (dst_y0, dst_y1) = luma.split_at_mut(y_plane.stride);
            let cy = y / 2;
            let dst_uv = &mut uv_plane.data[cy * uv_plane.stride..cy * uv_plane.stride + width];
            for x in (0..width).step_by(2) {
                let samples = [
                    rgb(&row0[x * 4..x * 4 + 4]),
                    rgb(&row0[(x + 1) * 4..(x + 2) * 4]),
                    rgb(&row1[x * 4..x * 4 + 4]),
                    rgb(&row1[(x + 1) * 4..(x + 2) * 4]),
                ];
                let mut sum = [0u16; 3];
                for (k, (r, g, b)) in samples.into_iter().enumerate() {
                    let y_value = bt601_y(r, g, b);
                    if k < 2 {
                        dst_y0[x + k] = y_value;
                    } else {
                        dst_y1[x + k - 2] = y_value;
                    }
                    sum[0] += u16::from(r);
                    sum[1] += u16::from(g);
                    sum[2] += u16::from(b);
                }
                // One 4:2:0 chroma sample represents a block of four luma samples.
                let [r, g, b] = sum.map(|channel| ((channel + 2) / 4) as u8);
                dst_uv[x] = bt601_cb(r, g, b);
                dst_uv[x + 1] = bt601_cr(r, g, b);
            }
        }
    }
    Ok(Some(out.into_shared()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn randr_lookup_uses_the_configuration_epoch_and_rejects_stale_replies() {
        let resources = randr::GetScreenResourcesCurrentReply {
            timestamp: 108,
            config_timestamp: 45,
            ..Default::default()
        };
        assert_eq!(randr_config_epoch(&resources), 45);
        assert!(require_current_randr(randr::SetConfig::SUCCESS).is_ok());
        assert!(require_current_randr(randr::SetConfig::INVALID_CONFIG_TIME).is_err());
        assert!(require_current_randr(randr::SetConfig::INVALID_TIME).is_err());
        assert!(require_current_randr(randr::SetConfig::FAILED).is_err());
    }

    #[test]
    fn managed_window_ids_validate_the_property_without_capturing_frame_aliases() {
        let ids = [7u32, 4, 0, 7, 5];
        let valid = xproto::GetPropertyReply {
            format: 32, sequence: 0, length: 0, type_: AtomEnum::WINDOW.into(),
            bytes_after: 0, value_len: ids.len() as u32,
            value: ids.into_iter().flat_map(u32::to_ne_bytes).collect(),
        };
        assert_eq!(managed_window_ids(&valid, 4), Some(vec![7, 5]));
        let empty = xproto::GetPropertyReply {value_len: 0, value: vec![], ..valid.clone()};
        assert_eq!(managed_window_ids(&empty, 4), Some(vec![]));
        for invalid in [
            xproto::GetPropertyReply {type_: AtomEnum::CARDINAL.into(), ..valid.clone()},
            xproto::GetPropertyReply {format: 16, ..valid.clone()},
            xproto::GetPropertyReply {bytes_after: 4, ..valid.clone()},
            xproto::GetPropertyReply {value_len: 4, ..valid.clone()},
        ] {
            assert_eq!(managed_window_ids(&invalid, 4), None);
        }
    }


    #[test]
    fn the_primary_clone_keeps_the_crtc_id_regardless_of_output_order() {
        let display = |name: &str, primary| X11Display {
            id: 12, name: name.to_string(), x: 99, y: 8, width: 1920, height: 1080, primary,
        };
        let mut secondary_first = [display("DP-1", false)];
        let mut primary_first = [display("HDMI-2", true)];
        assert!(!retain_cloned_output(&mut secondary_first, 99, "another", true));
        assert!(retain_cloned_output(&mut secondary_first, 12, "HDMI-2", true));
        assert!(retain_cloned_output(&mut primary_first, 12, "DP-1", false));
        assert_eq!(secondary_first, primary_first);
        assert_eq!(secondary_first[0], display("HDMI-2", true));
        assert!(retain_cloned_output(&mut primary_first, 12, "", true));
        assert_eq!(primary_first[0].name, "HDMI-2");
    }

    #[test]
    fn window_cursor_origin_requires_a_translation_on_the_same_screen() {
        let reply = |same_screen, dst_x, dst_y| xproto::TranslateCoordinatesReply {
            same_screen, sequence: 0, length: 0, child: 0, dst_x, dst_y,
        };
        assert_eq!(window_cursor_origin(None), None);
        assert_eq!(window_cursor_origin(Some(reply(false, 0, 0))), None);
        assert_eq!(window_cursor_origin(Some(reply(true, 0, 0))), Some((0, 0)));
        assert_eq!(window_cursor_origin(Some(reply(true, -24, 300))), Some((-24, 300)));
    }

    #[test]
    fn channel_scaling_uses_the_visual_mask() {
        assert_eq!(channel(0xff0000, 0xff0000), 255.0);
        assert_eq!(channel(0x00f800, 0x00f800), 255.0);
        assert_eq!(channel(0x000000, 0xff0000), 0.0);
    }

    #[test]
    fn cursor_image_blends_and_clips_bgr_pixels() {
        let mut pixels = vec![0u8; 4 * 4 * 4];
        // XFixes returns green already scaled by its 128/255 alpha.
        let cursor = [0xffff0000, 0x80008000];
        blend_cursor_image(&cursor, 2, 1, 1, 1, &mut pixels, 4, 4, 16);
        let red = 16 + 4;
        assert_eq!(&pixels[red..red + 3], &[0, 0, 255]);
        let green = red + 4;
        assert_eq!(&pixels[green..green + 3], &[0, 128, 0]);
        assert_eq!(&pixels[..3], &[0, 0, 0]);

        let untouched = pixels.clone();
        blend_cursor_image(&cursor, 2, 1, -1, -1, &mut pixels, 4, 4, 16);
        assert_eq!(pixels, untouched);

        let mut background = [0_u8, 64, 192, 77, 110, 120, 130, 88];
        blend_cursor_image(
            &[0x80604020, 0x00000000], 2, 1, 0, 0, &mut background, 2, 1, 8,
        );
        assert_eq!(background, [32, 96, 192, 77, 110, 120, 130, 88]);
    }

    #[test]
    fn premultiplied_white_edges_preserve_expected_coverage() {
        for alpha in 0..=255u32 {
            let cursor = [(alpha << 24) | (alpha << 16) | (alpha << 8) | alpha];
            for dst in 0..=255u8 {
                let mut pixels = [dst, dst, dst, 29];
                blend_cursor_image(&cursor, 1, 1, 0, 0, &mut pixels, 1, 1, 4);
                let reference = ((255.0 * f64::from(alpha) + f64::from(dst) * f64::from(255 - alpha)) / 255.0).round() as u8;
                assert_eq!(pixels, [reference, reference, reference, 29], "alpha={alpha}, dst={dst}");
            }
        }
    }

    #[test]
    fn nv12_chroma_averages_the_block_and_keeps_individual_luma() {
        let pool =
            BufferPool::new(2, 2, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601).unwrap();
        let visual = Visualtype {
            red_mask: 0x00ff0000,
            green_mask: 0x0000ff00,
            blue_mask: 0x000000ff,
            ..Default::default()
        };
        // Red and green above blue and white; four padding bytes per source row.
        let pixels = [
            0u8, 0, 255, 0, 0, 255, 0, 0, 199, 199, 199, 199, 255, 0, 0, 0, 255, 255, 255,
            0, 199, 199, 199, 199,
        ];
        let mut big_endian = pixels;
        for pixel in big_endian.chunks_exact_mut(4) {
            pixel.reverse();
        }
        for (little, bytes) in [(true, pixels), (false, big_endian)] {
            let frame = convert_zpixmap(little, &bytes, visual, 2, 2, &pool)
                .unwrap()
                .unwrap();
            let lock = frame.lock_read().unwrap();
            let y = lock.plane(0).unwrap();
            let uv = lock.plane(1).unwrap();
            assert_eq!(&y.data[..2], &[82, 144]);
            assert_eq!(&y.data[y.stride..y.stride + 2], &[41, 235]);
            assert_eq!(&uv.data[..2], &[128, 128]);
        }
    }

    #[test]
    fn bt601_primary_colors_match_reference_values() {
        let cases = [
            ((255, 0, 0), (76..=86, 85..=95, 235..=240)),
            ((0, 255, 0), (140..=150, 49..=59, 29..=39)),
            ((0, 0, 255), (36..=46, 235..=240, 105..=115)),
        ];
        for ((r, g, b), (yr, ur, vr)) in cases {
            assert!(yr.contains(&bt601_y(r, g, b)), "Y rojo/verde/azul");
            assert!(ur.contains(&bt601_cb(r, g, b)), "Cb rojo/verde/azul");
            assert!(vr.contains(&bt601_cr(r, g, b)), "Cr rojo/verde/azul");
        }
    }
}
