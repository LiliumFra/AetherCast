#![allow(unsafe_op_in_unsafe_fn)]
#![allow(non_upper_case_globals)]

//! Captura de pantalla/ventana por xdg-desktop-portal + PipeWire.
//!
//! El portal pide al usuario la fuente (Wayland/X11 no permiten enumerarla sin
//! consentimiento) y entrega un node id + fd de PipeWire. Esta primera versión
//! usa FFI directo de PipeWire/SPA (los bindings seguros publicados requieren
//! cabeceras PipeWire más nuevas que las de Ubuntu 22.04), copia buffers SHM o
//! MemFd/DMA-BUF mapeables a CPU y los convierte a NV12. El paso DMA-BUF→Vulkan
//! podrá reemplazar esa copia sin cambiar la API.

use crate::cv::{BufferPool, ColorMatrix, PIXEL_FORMAT_NV12_VIDEO_RANGE, PixelBuffer};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::PersistMode;
use libspa_sys::*;
use pipewire_sys::*;
use std::ffi::c_void;
use std::os::fd::{IntoRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

pub struct PortalCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PortalCapture {
    /// Abre el diálogo del portal y empieza la captura en segundo plano.
    pub fn start(cursor: bool, on_frame: impl Fn(PixelBuffer) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = std::thread::Builder::new()
            .name("midulive-portal-capture".into())
            .spawn(move || {
                if let Err(error) = run_capture(stop_thread, cursor, on_frame) {
                    log::warn!("Captura PipeWire/portal: {error}");
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for PortalCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn open_portal(cursor: bool) -> Result<(u32, OwnedFd), String> {
    let proxy = Screencast::new().await.map_err(|e| e.to_string())?;
    let session = proxy.create_session(Default::default()).await.map_err(|e| e.to_string())?;
    let cursor_mode = if cursor { CursorMode::EMBEDDED } else { CursorMode::HIDDEN };
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(cursor_mode)
                .set_sources(SourceType::MONITOR | SourceType::WINDOW)
                .set_multiple(false)
                .set_restore_token(None)
                .set_persist_mode(PersistMode::DoNot),
        )
        .await
        .map_err(|e| e.to_string())?;
    let response = proxy
        .start(&session, None, Default::default())
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    let stream = response.streams().first().ok_or("el portal no devolvió ninguna fuente")?.to_owned();
    let fd = proxy.open_pipe_wire_remote(&session, Default::default()).await.map_err(|e| e.to_string())?;
    Ok((stream.pipe_wire_node_id(), fd))
}

struct CaptureData {
    stream: *mut pw_stream,
    format: spa_video_info_raw,
    pool: Option<BufferPool>,
    failed: bool,
    on_frame: Box<dyn Fn(PixelBuffer) + Send>,
}

unsafe fn cstr(text: *const std::ffi::c_char) -> String {
    if text.is_null() {
        String::new()
    } else {
        std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned()
    }
}

unsafe extern "C" fn state_changed(data: *mut c_void, _old: pw_stream_state, state: pw_stream_state, error: *const std::ffi::c_char) {
    let data = &mut *(data as *mut CaptureData);
    if state == pw_stream_state_PW_STREAM_STATE_ERROR {
        data.failed = true;
        log::warn!("PipeWire stream: {}", cstr(error));
    }
}

unsafe extern "C" fn param_changed(data: *mut c_void, id: u32, param: *const spa_pod) {
    if param.is_null() || id != SPA_PARAM_Format {
        return;
    }
    let data = &mut *(data as *mut CaptureData);
    let mut info: spa_video_info_raw = std::mem::zeroed();
    if spa_format_video_raw_parse(param, &mut info) >= 0 {
        data.format = info;
        data.pool = None;
        log::info!("PipeWire: formato {} {}x{}", info.format, info.size.width, info.size.height);
        // El productor (xdpw/portal) ya negocia buffers MemFd tras fijar el
        // formato. No imponemos aquí un ParamBuffers fijo: un dataType sin
        // Choice/Flags invalida esa negociación en PipeWire 0.3.
    }
}

unsafe extern "C" fn process(data: *mut c_void) {
    let data = &mut *(data as *mut CaptureData);
    let buffer = pw_stream_dequeue_buffer(data.stream);
    if buffer.is_null() {
        return;
    }
    if let Some(frame) = convert_buffer(data, buffer) {
        (data.on_frame)(frame);
    }
    pw_stream_queue_buffer(data.stream, buffer);
}

unsafe fn loop_iterate(loop_: *mut pw_loop, timeout: i32) {
    if loop_.is_null() || (*loop_).control.is_null() {
        return;
    }
    let iface = &(*(*loop_).control).iface;
    let methods = iface.cb.funcs as *const spa_loop_control_methods;
    if methods.is_null() {
        return;
    }
    let object = iface.cb.data;
    if let Some(enter) = (*methods).enter {
        enter(object);
    }
    if let Some(iterate) = (*methods).iterate {
        iterate(object, timeout);
    }
    if let Some(leave) = (*methods).leave {
        leave(object);
    }
}

fn make_properties() -> *mut pw_properties {
    unsafe {
        pw_properties_new(
            b"media.type\0".as_ptr().cast::<std::ffi::c_char>(),
            b"Video\0".as_ptr().cast::<std::ffi::c_char>(),
            b"media.category\0".as_ptr().cast::<std::ffi::c_char>(),
            b"Capture\0".as_ptr().cast::<std::ffi::c_char>(),
            b"media.role\0".as_ptr().cast::<std::ffi::c_char>(),
            b"Screen\0".as_ptr().cast::<std::ffi::c_char>(),
            std::ptr::null::<std::ffi::c_char>(),
        )
    }
}


// Serializador POD mínimo para anunciar formatos con Choice/Range. No usamos
// `spa_format_video_raw_build` porque las cabeceras de PipeWire 0.3 pasan varias
// fracciones por valor a varargs que las leen como punteros (segfault).
fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_ne_bytes());
}

fn pad_pod(out: &mut Vec<u8>) {
    while out.len() % 8 != 0 {
        out.push(0);
    }
}

fn pod_header(out: &mut Vec<u8>, size: u32, type_: u32) {
    push_u32(out, size);
    push_u32(out, type_);
}

fn id_value(value: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    pod_header(&mut out, 4, SPA_TYPE_Id);
    push_u32(&mut out, value);
    push_u32(&mut out, 0);
    out
}

fn choice_header(out: &mut Vec<u8>, choice: u32, child_size: u32, child_type: u32, values: usize) {
    let size = 16 + child_size as usize * values;
    pod_header(out, size as u32, SPA_TYPE_Choice);
    push_u32(out, choice);
    push_u32(out, 0);
    pod_header(out, child_size, child_type);
}

fn property_choice_ids(out: &mut Vec<u8>, key: u32, values: &[u32]) {
    push_u32(out, key);
    push_u32(out, 0);
    choice_header(out, SPA_CHOICE_Enum, 4, SPA_TYPE_Id, values.len());
    for value in values {
        push_u32(out, *value);
    }
    pad_pod(out);
}

fn property_choice_rectangles(out: &mut Vec<u8>, key: u32, default: (u32, u32), min: (u32, u32), max: (u32, u32)) {
    push_u32(out, key);
    push_u32(out, 0);
    choice_header(out, SPA_CHOICE_Range, 8, SPA_TYPE_Rectangle, 3);
    for (width, height) in [default, min, max] {
        push_u32(out, width);
        push_u32(out, height);
    }
    pad_pod(out);
}

fn property_choice_fractions(out: &mut Vec<u8>, key: u32, default: (u32, u32), min: (u32, u32), max: (u32, u32)) {
    push_u32(out, key);
    push_u32(out, 0);
    choice_header(out, SPA_CHOICE_Range, 8, SPA_TYPE_Fraction, 3);
    for (num, denom) in [default, min, max] {
        push_u32(out, num);
        push_u32(out, denom);
    }
    pad_pod(out);
}

fn property_id(out: &mut Vec<u8>, key: u32, value: u32) {
    push_u32(out, key);
    push_u32(out, 0);
    out.extend_from_slice(&id_value(value));
}

/// SPA_PARAM_EnumFormat con formato, tamaño y fps negociables. El primer valor
/// es el preferido; PipeWire/el productor fijan uno dentro de los rangos.
fn video_enum_format_pod() -> Vec<u8> {
    let mut body = Vec::with_capacity(256);
    push_u32(&mut body, SPA_TYPE_OBJECT_Format);
    push_u32(&mut body, SPA_PARAM_EnumFormat);
    property_id(&mut body, SPA_FORMAT_mediaType, SPA_MEDIA_TYPE_video);
    property_id(&mut body, SPA_FORMAT_mediaSubtype, SPA_MEDIA_SUBTYPE_raw);
    property_choice_ids(
        &mut body,
        SPA_FORMAT_VIDEO_format,
        &[
            // En Choice/Enum el primer valor es el default y las alternativas
            // empiezan en el segundo; repetirlo es necesario para intersectar
            // correctamente con productores que fijan ese mismo formato.
            SPA_VIDEO_FORMAT_BGRx,
            SPA_VIDEO_FORMAT_BGRx,
            SPA_VIDEO_FORMAT_RGBx,
            SPA_VIDEO_FORMAT_BGRA,
            SPA_VIDEO_FORMAT_RGBA,
            SPA_VIDEO_FORMAT_RGB,
            SPA_VIDEO_FORMAT_NV12,
            SPA_VIDEO_FORMAT_I420,
            SPA_VIDEO_FORMAT_YUY2,
        ],
    );
    property_choice_rectangles(&mut body, SPA_FORMAT_VIDEO_size, (1280, 720), (1, 1), (4096, 4096));
    property_choice_fractions(&mut body, SPA_FORMAT_VIDEO_framerate, (30, 1), (0, 1), (1000, 1));
    // xdg-desktop-portal-wlr exige maxFramerate durante la intersección de
    // formatos. En salidas anidadas puede anunciar 0/1 (refresh desconocido),
    // así que el rango empieza explícitamente en cero.
    property_choice_fractions(&mut body, SPA_FORMAT_VIDEO_maxFramerate, (30, 1), (0, 1), (1000, 1));

    let mut out = Vec::with_capacity(body.len() + 8);
    pod_header(&mut out, body.len() as u32, SPA_TYPE_Object);
    out.extend_from_slice(&body);
    pad_pod(&mut out);
    out
}

fn run_capture(stop: Arc<AtomicBool>, cursor: bool, on_frame: impl Fn(PixelBuffer) + Send + 'static) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let (node_id, fd) = runtime.block_on(open_portal(cursor))?;
    drop(runtime);
    log::info!("Portal PipeWire: fuente node {node_id}");

    unsafe {
        pw_init(std::ptr::null_mut(), std::ptr::null_mut());
        let mainloop = pw_main_loop_new(std::ptr::null());
        if mainloop.is_null() {
            return Err("no se pudo crear pw_main_loop".into());
        }
        let result = run_pipewire_loop(mainloop, node_id, fd, stop, on_frame);
        pw_main_loop_destroy(mainloop);
        result
    }
}

unsafe fn run_pipewire_loop(
    mainloop: *mut pw_main_loop,
    node_id: u32,
    fd: OwnedFd,
    stop: Arc<AtomicBool>,
    on_frame: impl Fn(PixelBuffer) + Send + 'static,
) -> Result<(), String> {
    let pw_loop = pw_main_loop_get_loop(mainloop);
    let context = pw_context_new(pw_loop, std::ptr::null_mut(), 0);
    if context.is_null() {
        return Err("no se pudo crear pw_context".into());
    }
    let core = pw_context_connect_fd(context, fd.into_raw_fd(), std::ptr::null_mut(), 0);
    if core.is_null() {
        pw_context_destroy(context);
        return Err("no se pudo conectar al remote PipeWire del portal".into());
    }
    let stream = pw_stream_new(core, b"midulive-screen\0".as_ptr().cast(), make_properties());
    if stream.is_null() {
        pw_core_disconnect(core);
        pw_context_destroy(context);
        return Err("no se pudo crear pw_stream".into());
    }

    let mut data = Box::new(CaptureData {
        stream,
        format: std::mem::zeroed(),
        pool: None,
        failed: false,
        on_frame: Box::new(on_frame),
    });
    let data_ptr = data.as_mut() as *mut CaptureData as *mut c_void;
    let mut hook: spa_hook = std::mem::zeroed();
    let mut events: pw_stream_events = std::mem::zeroed();
    events.version = PW_VERSION_STREAM_EVENTS;
    events.state_changed = Some(state_changed);
    events.param_changed = Some(param_changed);
    events.process = Some(process);
    pw_stream_add_listener(stream, &mut hook, &events, data_ptr);

    let enum_format = video_enum_format_pod();
    let mut params = [enum_format.as_ptr() as *const spa_pod];
    let rc = pw_stream_connect(
        stream,
        SPA_DIRECTION_INPUT,
        node_id,
        pw_stream_flags_PW_STREAM_FLAG_AUTOCONNECT | pw_stream_flags_PW_STREAM_FLAG_MAP_BUFFERS,
        params.as_mut_ptr(),
        params.len() as u32,
    );
    if rc < 0 {
        pw_stream_destroy(stream);
        pw_core_disconnect(core);
        pw_context_destroy(context);
        return Err(format!("pw_stream_connect falló ({rc})"));
    }

    while !stop.load(Ordering::Acquire) && !data.failed {
        loop_iterate(pw_loop, 100);
    }
    pw_stream_disconnect(stream);
    pw_stream_destroy(stream);
    pw_core_disconnect(core);
    pw_context_destroy(context);
    drop(data);
    Ok(())
}

unsafe fn copy_data(data: *mut spa_data) -> Option<(Vec<u8>, i32)> {
    if data.is_null() || (*data).chunk.is_null() {
        return None;
    }
    let chunk = &*(*data).chunk;
    let (offset, size, stride) = (chunk.offset as usize, chunk.size as usize, chunk.stride);
    if size == 0 {
        return None;
    }
    match (*data).type_ {
        SPA_DATA_MemPtr => {
            if (*data).data.is_null() {
                return None;
            }
            let maxsize = (*data).maxsize as usize;
            let end = offset.checked_add(size)?;
            if end > maxsize {
                return None;
            }
            let memory = std::slice::from_raw_parts((*data).data as *const u8, maxsize);
            Some((memory[offset..end].to_vec(), stride))
        }
        SPA_DATA_MemFd | SPA_DATA_DmaBuf => {
            let fd = (*data).fd as i32;
            if fd < 0 {
                return None;
            }
            let base_offset = (*data).mapoffset as usize + offset;
            let page = libc::sysconf(libc::_SC_PAGE_SIZE);
            if page <= 0 {
                return None;
            }
            let page = page as usize;
            let aligned = base_offset / page * page;
            let delta = base_offset - aligned;
            let length = delta.checked_add(size)?;
            let mut stat: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut stat) != 0 {
                return None;
            }
            let end = base_offset.checked_add(size)? as u64;
            if stat.st_size > 0 && end > stat.st_size as u64 {
                return None;
            }
            let mapped = libc::mmap(std::ptr::null_mut(), length, libc::PROT_READ, libc::MAP_SHARED, fd, aligned as i64);
            if mapped == libc::MAP_FAILED {
                return None;
            }
            let bytes = std::slice::from_raw_parts((mapped as *const u8).add(delta), size).to_vec();
            libc::munmap(mapped, length);
            Some((bytes, stride))
        }
        other => {
            log::debug!("PipeWire: tipo de buffer no soportado para copia CPU: {other}");
            None
        }
    }
}

unsafe fn convert_buffer(user_data: &mut CaptureData, buffer: *mut pw_buffer) -> Option<PixelBuffer> {
    if buffer.is_null() || (*buffer).buffer.is_null() {
        return None;
    }
    let (width, height) = (user_data.format.size.width, user_data.format.size.height);
    if width < 2 || height < 2 || width % 2 != 0 || height % 2 != 0 {
        return None;
    }
    if user_data.pool.is_none() {
        user_data.pool = BufferPool::new(width, height, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601);
    }
    let pool = user_data.pool.as_ref()?;
    let format = user_data.format.format;
    let spa_buffer = &*(*buffer).buffer;
    if spa_buffer.n_datas == 0 || spa_buffer.datas.is_null() {
        return None;
    }
    let mut planes = Vec::new();
    for index in 0..spa_buffer.n_datas as isize {
        planes.push(copy_data(spa_buffer.datas.offset(index))?);
    }
    match format {
        SPA_VIDEO_FORMAT_NV12 => copy_nv12_planes(&planes, width, height, pool),
        SPA_VIDEO_FORMAT_I420 => convert_i420(&planes, width, height, pool),
        SPA_VIDEO_FORMAT_YUY2 => convert_yuy2(&planes, width, height, pool),
        SPA_VIDEO_FORMAT_RGBx | SPA_VIDEO_FORMAT_RGBA | SPA_VIDEO_FORMAT_BGRx | SPA_VIDEO_FORMAT_BGRA => {
            convert_packed_rgba(&planes, width, height, pool, format)
        }
        _ => None,
    }
}

fn write_rows(dst: &mut [u8], dst_stride: usize, src: &[u8], src_stride: usize, bytes: usize, rows: usize) {
    if src_stride <= 0 {
        return;
    }
    let src_stride = src_stride as usize;
    for y in 0..rows {
        let (src_start, dst_start) = (y * src_stride, y * dst_stride);
        if src_start + bytes <= src.len() && dst_start + bytes <= dst.len() {
            dst[dst_start..dst_start + bytes].copy_from_slice(&src[src_start..src_start + bytes]);
        }
    }
}

fn copy_nv12_planes(planes: &[(Vec<u8>, i32)], width: u32, height: u32, pool: &BufferPool) -> Option<PixelBuffer> {
    if planes.len() < 2 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let mut out = pool.next_mut()?;
    {
        let mut lock = out.lock()?;
        {
            let plane = lock.plane_mut(0)?;
            write_rows(plane.data, plane.stride, &planes[0].0, planes[0].1 as usize, w, h);
        }
        {
            let plane = lock.plane_mut(1)?;
            write_rows(plane.data, plane.stride, &planes[1].0, planes[1].1 as usize, w, h / 2);
        }
    }
    Some(out.into_shared())
}

fn convert_i420(planes: &[(Vec<u8>, i32)], width: u32, height: u32, pool: &BufferPool) -> Option<PixelBuffer> {
    if planes.len() < 3 {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let mut out = pool.next_mut()?;
    {
        let mut lock = out.lock()?;
        {
            let plane = lock.plane_mut(0)?;
            write_rows(plane.data, plane.stride, &planes[0].0, planes[0].1 as usize, w, h);
        }
        let plane = lock.plane_mut(1)?;
        for cy in 0..h / 2 {
            let uvw = w / 2;
            let u_start = cy * planes[1].1.max(0) as usize;
            let v_start = cy * planes[2].1.max(0) as usize;
            let dst = &mut plane.data[cy * plane.stride..cy * plane.stride + w];
            for x in 0..uvw {
                if u_start + x < planes[1].0.len() && v_start + x < planes[2].0.len() {
                    dst[x * 2] = planes[1].0[u_start + x];
                    dst[x * 2 + 1] = planes[2].0[v_start + x];
                }
            }
        }
    }
    Some(out.into_shared())
}

fn convert_yuy2(planes: &[(Vec<u8>, i32)], width: u32, height: u32, pool: &BufferPool) -> Option<PixelBuffer> {
    let (src, stride) = planes.first()?;
    let (w, h) = (width as usize, height as usize);
    let stride = (*stride).max((w * 2) as i32) as usize;
    let mut out = pool.next_mut()?;
    {
        let mut lock = out.lock()?;
        for y in 0..h {
            let start = y * stride;
            if start + w * 2 > src.len() { break; }
            let row = &src[start..start + w * 2];
            {
                let y_plane = lock.plane_mut(0)?;
                let dst = &mut y_plane.data[y * y_plane.stride..y * y_plane.stride + w];
                for x in 0..w { dst[x] = row[x * 2]; }
            }
            if y % 2 == 0 {
                let uv_plane = lock.plane_mut(1)?;
                let cy = y / 2;
                let dst = &mut uv_plane.data[cy * uv_plane.stride..cy * uv_plane.stride + w];
                for x in 0..w / 2 {
                    dst[x * 2] = row[x * 4 + 1];
                    dst[x * 2 + 1] = row[x * 4 + 3];
                }
            }
        }
    }
    Some(out.into_shared())
}

fn convert_packed_rgba(planes: &[(Vec<u8>, i32)], width: u32, height: u32, pool: &BufferPool, format: spa_video_format) -> Option<PixelBuffer> {
    let (src, stride) = planes.first()?;
    let (w, h) = (width as usize, height as usize);
    let stride = (*stride).max((w * 4) as i32) as usize;
    // Nombres SPA en orden de bytes en memoria para los formatos little-endian habituales.
    let swap_rb = matches!(format, SPA_VIDEO_FORMAT_RGBx | SPA_VIDEO_FORMAT_RGBA);
    let mut out = pool.next_mut()?;
    {
        let mut lock = out.lock()?;
        {
            let y_plane = lock.plane_mut(0)?;
            for y in 0..h {
                let start = y * stride;
                if start + w * 4 > src.len() { break; }
                let row = &src[start..start + w * 4];
                let dst = &mut y_plane.data[y * y_plane.stride..y * y_plane.stride + w];
                for x in 0..w {
                    let (c0, c2) = (row[x * 4] as f32, row[x * 4 + 2] as f32);
                    let (r, b) = if swap_rb { (c0, c2) } else { (c2, c0) };
                    let g = row[x * 4 + 1] as f32;
                    dst[x] = (16.0 + (0.299 * r + 0.587 * g + 0.114 * b) * 219.0 / 255.0).round().clamp(16.0, 235.0) as u8;
                }
            }
        }
        {
            let uv_plane = lock.plane_mut(1)?;
            for cy in 0..h / 2 {
                let y = cy * 2;
                let start = y * stride;
                if start + w * 4 > src.len() { break; }
                let row = &src[start..start + w * 4];
                let dst = &mut uv_plane.data[cy * uv_plane.stride..cy * uv_plane.stride + w];
                for cx in 0..w / 2 {
                    let x = cx * 2;
                    let (c0, c2) = (row[x * 4] as f32, row[x * 4 + 2] as f32);
                    let (r, b) = if swap_rb { (c0, c2) } else { (c2, c0) };
                    let g = row[x * 4 + 1] as f32;
                    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                    let cb = (b - luma) / 1.772 * 224.0 / 255.0;
                    let cr = (r - luma) / 1.402 * 224.0 / 255.0;
                    dst[cx * 2] = (128.0 + cb).round().clamp(16.0, 240.0) as u8;
                    dst[cx * 2 + 1] = (128.0 + cr).round().clamp(16.0, 240.0) as u8;
                }
            }
        }
    }
    Some(out.into_shared())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_format_pod_is_aligned_and_has_object_header() {
        let pod = video_enum_format_pod();
        assert_eq!(pod.len() % 8, 0);
        assert_eq!(u32::from_ne_bytes(pod[0..4].try_into().unwrap()) as usize + 8, pod.len());
        assert_eq!(u32::from_ne_bytes(pod[4..8].try_into().unwrap()), SPA_TYPE_Object);
        assert_eq!(u32::from_ne_bytes(pod[8..12].try_into().unwrap()), SPA_TYPE_OBJECT_Format);
        assert_eq!(u32::from_ne_bytes(pod[12..16].try_into().unwrap()), SPA_PARAM_EnumFormat);
    }
}
