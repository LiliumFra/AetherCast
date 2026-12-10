//! Captura de pantalla/ventana X11.
//!
//! X11 no necesita xdg-desktop-portal para leer el contenido de la sesión del
//! usuario. Este backend usa `x11rb` (sin exponer FFI al crate principal), copia
//! el resultado de `GetImage` a CPU y lo convierte a NV12. Es el equivalente
//! funcional del primer backend PipeWire: correcto para validación y como
//! fallback, pendiente de sustituir por DMA-BUF/Vulkan en el camino zero-copy.

use crate::cv::{BufferPool, ColorMatrix, PIXEL_FORMAT_NV12_VIDEO_RANGE, PixelBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, ImageOrder, MapState, Visualtype, Window};
use x11rb::protocol::{randr, xproto};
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
        if cursor {
            log::warn!("Captura X11: el cursor embebido aún no está implementado");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = std::thread::Builder::new()
            .name("midulive-x11-capture".into())
            .spawn(move || {
                if let Err(error) = run_capture(stop_thread, target, fps, on_frame) {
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
    let primary_output = conn.randr_get_output_primary(screen.root).ok().and_then(|cookie| cookie.reply().ok()).map(|reply| reply.output);
    let mut displays = Vec::new();
    let mut seen_crtcs = Vec::new();
    for output in resources.outputs {
        let Some(info) = conn.randr_get_output_info(output, resources.timestamp).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        if info.crtc == 0 || seen_crtcs.contains(&info.crtc) {
            continue;
        }
        let Some(crtc) = conn.randr_get_crtc_info(info.crtc, resources.timestamp).ok().and_then(|cookie| cookie.reply().ok()) else { continue };
        if crtc.width < 2 || crtc.height < 2 {
            continue;
        }
        seen_crtcs.push(info.crtc);
        let name = String::from_utf8_lossy(&info.name).trim().to_string();
        displays.push(X11Display {
            id: info.crtc,
            name: if name.is_empty() { format!("Salida {}", info.crtc) } else { name },
            x: i32::from(crtc.x),
            y: i32::from(crtc.y),
            width: u32::from(crtc.width),
            height: u32::from(crtc.height),
            primary: primary_output == Some(output),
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
    let end = reply.value.iter().position(|byte| *byte == 0).unwrap_or(reply.value.len());
    let text = String::from_utf8_lossy(&reply.value[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn wm_class(conn: &RustConnection, window: Window) -> Option<String> {
    let reply = conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 4096).ok()?.reply().ok()?;
    let mut parts = reply.value.split(|byte| *byte == 0).filter(|part| !part.is_empty());
    let class = parts.next_back().or_else(|| parts.next())?;
    let text = String::from_utf8_lossy(class).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn windows_on(conn: &RustConnection, screen_num: usize) -> Result<Vec<X11Window>, String> {
    let screen = screen(conn, screen_num)?;
    let tree = conn.query_tree(screen.root).ok().and_then(|cookie| cookie.reply().ok()).ok_or_else(|| "no se pudo enumerar ventanas X11".to_string())?;
    let net_wm_name = intern(conn, b"_NET_WM_NAME")?;
    let utf8 = intern(conn, b"UTF8_STRING")?;
    let mut windows = Vec::new();
    for window in tree.children {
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

fn run_capture(stop: Arc<AtomicBool>, target: X11Target, fps: u32, on_frame: impl Fn(PixelBuffer) + Send + 'static) -> Result<(), String> {
    let (conn, screen_num) = connect()?;
    let frame_time = Duration::from_secs_f64(1.0 / fps.clamp(1, 60) as f64);
    let mut pool: Option<BufferPool> = None;
    while !stop.load(Ordering::Acquire) {
        let start = Instant::now();
        match grab_frame(&conn, screen_num, target, &mut pool) {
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

fn grab_frame(conn: &RustConnection, screen_num: usize, target: X11Target, pool: &mut Option<BufferPool>) -> Result<Option<PixelBuffer>, String> {
    let screen = screen(conn, screen_num)?;
    let (drawable, x, y, width, height) = match target {
        X11Target::Display(id) => {
            let display = displays_on(conn, screen_num)?.into_iter().find(|display| display.id == id);
            let Some(display) = display else { return Err(format!("la salida X11 {id} ya no existe")); };
            (screen.root, display.x, display.y, display.width, display.height)
        }
        X11Target::Window(window) => {
            let Some(geometry) = conn.get_geometry(window).ok().and_then(|cookie| cookie.reply().ok()) else {
                return Err(format!("la ventana X11 {window} no existe"));
            };
            (window, 0, 0, u32::from(geometry.width), u32::from(geometry.height))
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
    convert_zpixmap(conn, &image.data, visual, width as usize, height as usize, pool)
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

fn convert_zpixmap(
    conn: &RustConnection,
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
    let little = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
    let mut out = pool.next_mut().ok_or_else(|| "no se pudo asignar el frame NV12".to_string())?;
    {
        let mut lock = out.lock().ok_or_else(|| "no se pudo bloquear el frame NV12".to_string())?;
        {
            let y_plane = lock.plane_mut(0).ok_or_else(|| "frame NV12 sin plano Y".to_string())?;
            for y in 0..height {
                let row = &src[y * stride..y * stride + width * 4];
                let dst = &mut y_plane.data[y * y_plane.stride..y * y_plane.stride + width];
                for x in 0..width {
                    let rgba = pixel(&row[x * 4..x * 4 + 4], little);
                    let r = channel(rgba, visual.red_mask);
                    let g = channel(rgba, visual.green_mask);
                    let b = channel(rgba, visual.blue_mask);
                    dst[x] = (16.0 + (0.299 * r + 0.587 * g + 0.114 * b) * 219.0 / 255.0).round().clamp(16.0, 235.0) as u8;
                }
            }
        }
        {
            let uv_plane = lock.plane_mut(1).ok_or_else(|| "frame NV12 sin plano UV".to_string())?;
            for cy in 0..height / 2 {
                let y = cy * 2;
                let row = &src[y * stride..y * stride + width * 4];
                let dst = &mut uv_plane.data[cy * uv_plane.stride..cy * uv_plane.stride + width];
                for cx in 0..width / 2 {
                    let x = cx * 2;
                    let rgba = pixel(&row[x * 4..x * 4 + 4], little);
                    let r = channel(rgba, visual.red_mask);
                    let g = channel(rgba, visual.green_mask);
                    let b = channel(rgba, visual.blue_mask);
                    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                    let cb = (b - luma) / 1.772 * 224.0 / 255.0;
                    let cr = (r - luma) / 1.402 * 224.0 / 255.0;
                    dst[cx * 2] = (128.0 + cb).round().clamp(16.0, 240.0) as u8;
                    dst[cx * 2 + 1] = (128.0 + cr).round().clamp(16.0, 240.0) as u8;
                }
            }
        }
    }
    Ok(Some(out.into_shared()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_scaling_uses_the_visual_mask() {
        assert_eq!(channel(0xff0000, 0xff0000), 255.0);
        assert_eq!(channel(0x00f800, 0x00f800), 255.0);
        assert_eq!(channel(0x000000, 0xff0000), 0.0);
    }
}
