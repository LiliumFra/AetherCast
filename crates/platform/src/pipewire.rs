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
use std::collections::VecDeque;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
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

fn portal_token_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config")))?;
    Some(base.join("midulive").join("portal-restore-token"))
}

fn load_portal_token() -> Option<String> {
    let token = std::fs::read_to_string(portal_token_path()?).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

fn save_portal_token(token: &str) {
    let Some(path) = portal_token_path() else { return };
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true).mode(0o600);
    if let Ok(mut file) = options.open(&path) {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let _ = file.write_all(token.as_bytes());
        let _ = file.write_all(b"\n");
        drop(file);
        // OpenOptions::mode sólo aplica al crearlo; el token debe quedar privado
        // también si ya existía con una umask o permisos más abiertos.
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

async fn open_portal_attempt(
    cursor: bool,
    restore_token: Option<&str>,
    persist_mode: PersistMode,
) -> Result<(u32, OwnedFd, Option<String>), String> {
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
                .set_restore_token(restore_token)
                .set_persist_mode(persist_mode),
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
    Ok((
        stream.pipe_wire_node_id(),
        fd,
        response.restore_token().map(ToOwned::to_owned),
    ))
}

async fn open_portal(cursor: bool) -> Result<(u32, OwnedFd), String> {
    let persistence = std::env::var("MIDULIVE_PORTAL_PERSIST")
        .map(|value| !matches!(value.as_str(), "0" | "false" | "no"))
        .unwrap_or(true);
    if !persistence {
        let (node_id, fd, _) = open_portal_attempt(cursor, None, PersistMode::DoNot).await?;
        return Ok((node_id, fd));
    }
    let saved = load_portal_token();
    let persistent = open_portal_attempt(cursor, saved.as_deref(), PersistMode::ExplicitlyRevoked).await;
    let (node_id, fd, token) = match persistent {
        Ok(result) => result,
        Err(error) => {
            log::warn!("Portal persistente no disponible; se reintenta sin restauración: {error}");
            open_portal_attempt(cursor, None, PersistMode::DoNot).await?
        }
    };
    if let Some(token) = token {
        save_portal_token(&token);
    }
    Ok((node_id, fd))
}

struct CaptureData {
    stream: *mut pw_stream,
    format: spa_video_info_raw,
    pool: Option<BufferPool>,
    failed: bool,
    dmabuf_checked: bool,
    dmabuf_device: Option<wgpu::Device>,
    dmabuf_import_failed: bool,
    held_dmabufs: VecDeque<*mut pw_buffer>,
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
    const DMABUF_HOLD_FRAMES: usize = 2;

    let data = &mut *(data as *mut CaptureData);
    let buffer = pw_stream_dequeue_buffer(data.stream);
    if buffer.is_null() {
        return;
    }
    let mut imported_dmabuf = false;
    if let Some(frame) = convert_buffer(data, buffer) {
        imported_dmabuf = frame.gpu_texture().is_some();
        (data.on_frame)(frame);
    }
    if imported_dmabuf {
        // El compositor puede seguir muestreando la textura importada durante el
        // render en vuelo. Retenemos dos rotaciones de buffers antes de devolver
        // este DMA-BUF al productor; sin GPU el camino nunca entra aquí.
        data.held_dmabufs.push_back(buffer);
        if data.held_dmabufs.len() > DMABUF_HOLD_FRAMES {
            if let Some(old) = data.held_dmabufs.pop_front() {
                pw_stream_queue_buffer(data.stream, old);
            }
        }
    } else {
        pw_stream_queue_buffer(data.stream, buffer);
    }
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
    // SAFETY: todos los pares son cadenas NUL estáticas y la lista termina en un
    // puntero nulo, como exige la constructora variádica de PipeWire.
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

fn property_choice_longs(out: &mut Vec<u8>, key: u32, values: &[i64]) {
    push_u32(out, key);
    push_u32(out, 0);
    choice_header(out, SPA_CHOICE_Enum, 8, SPA_TYPE_Long, values.len());
    for value in values {
        out.extend_from_slice(&value.to_ne_bytes());
    }
    pad_pod(out);
}

/// SPA_PARAM_EnumFormat con formato, tamaño y fps negociables. El primer valor
/// es el preferido; PipeWire/el productor fijan uno dentro de los rangos.
fn video_enum_format_pod(dma_buf: bool) -> Vec<u8> {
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
    if dma_buf {
        // DRM_FORMAT_MOD_LINEAR. Es el único modificador que anunciamos hasta
        // implementar la enumeración completa de modificadores Vulkan; si el
        // productor no puede usarlo seguirá negociando MemFd/SHM. El valor por
        // defecto se repite como primera alternativa porque así intersectan los Choice/Enum de SPA.
        property_choice_longs(&mut body, SPA_FORMAT_VIDEO_modifier, &[0, 0]);
    }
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

    // SAFETY: PipeWire se inicializa una vez por captura con argumentos nulos
    // válidos; el mainloop creado se destruye antes de salir por todos los caminos.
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
        dmabuf_checked: false,
        dmabuf_device: None,
        dmabuf_import_failed: false,
        held_dmabufs: VecDeque::new(),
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

    let enum_format = video_enum_format_pod(crate::vulkan_shared::dma_buf_supported());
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
    while let Some(buffer) = data.held_dmabufs.pop_front() {
        pw_stream_queue_buffer(stream, buffer);
    }
    pw_stream_disconnect(stream);
    pw_stream_destroy(stream);
    pw_core_disconnect(core);
    pw_context_destroy(context);
    drop(data);
    Ok(())
}

struct DataMapping {
    ptr: *const u8,
    len: usize,
    mmap: Option<(*mut c_void, usize)>,
}

impl DataMapping {
    fn as_slice(&self) -> &[u8] {
        // SAFETY: el constructor valida que `len` bytes son legibles. En MemPtr el
        // buffer PipeWire sigue desencolado durante la conversión; en MemFd/DmaBuf
        // el mmap vive en el guardián hasta terminar la lectura.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for DataMapping {
    fn drop(&mut self) {
        if let Some((mapped, length)) = self.mmap.take() {
            // SAFETY: `mapped,length` proceden del mmap guardado y se liberan una vez.
            unsafe { libc::munmap(mapped, length) };
        }
    }
}

unsafe fn map_data(data: *mut spa_data) -> Option<(DataMapping, i32)> {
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
            let base = (*data).data as *const u8;
            Some((
                DataMapping {
                    ptr: base.add(offset),
                    len: size,
                    mmap: None,
                },
                stride,
            ))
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
            Some((
                DataMapping {
                    ptr: (mapped as *const u8).add(delta),
                    len: size,
                    mmap: Some((mapped, length)),
                },
                stride,
            ))
        }
        other => {
            log::debug!("PipeWire: tipo de buffer no soportado para copia CPU: {other}");
            None
        }
    }
}

unsafe fn copy_data(data: *mut spa_data) -> Option<(Vec<u8>, i32)> {
    let (mapping, stride) = map_data(data)?;
    Some((mapping.as_slice().to_vec(), stride))
}


fn duplicate_fd(fd: i32) -> Option<OwnedFd> {
    // SAFETY: fcntl sólo duplica el descriptor. Comprobamos el resultado antes de
    // envolverlo en OwnedFd, que ahora posee exactamente esa copia.
    let duplicated = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duplicated < 0 {
        return None;
    }
    // SAFETY: `duplicated` es un fd nuevo y válido cuya propiedad transferimos.
    Some(unsafe { OwnedFd::from_raw_fd(duplicated) })
}

fn dmabuf_device(data: &mut CaptureData) -> Option<wgpu::Device> {
    if data.dmabuf_import_failed {
        return None;
    }
    if !data.dmabuf_checked {
        data.dmabuf_checked = true;
        data.dmabuf_device = crate::vulkan_shared::shared()
            .ok()
            .filter(|shared| {
                shared
                    .device
                    .features()
                    .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
            })
            .map(|shared| shared.device.clone());
    }
    data.dmabuf_device.clone()
}

unsafe fn import_dmabuf_frame(
    user_data: &mut CaptureData,
    spa_buffer: &spa_buffer,
    width: u32,
    height: u32,
    format: spa_video_format,
) -> Option<PixelBuffer> {
    if user_data.dmabuf_import_failed || spa_buffer.n_datas != 1 || spa_buffer.datas.is_null() {
        return None;
    }
    let packed = match format {
        SPA_VIDEO_FORMAT_BGRx | SPA_VIDEO_FORMAT_BGRA => crate::dmabuf::DmaBufPackedFormat::Bgra,
        SPA_VIDEO_FORMAT_RGBx | SPA_VIDEO_FORMAT_RGBA => crate::dmabuf::DmaBufPackedFormat::Rgba,
        _ => return None,
    };
    // SAFETY: el buffer PipeWire está desencolado y `n_datas == 1`; leemos sólo
    // la metadata del primer plano mientras sigue bajo control del stream.
    let data = unsafe { &*spa_buffer.datas };
    if data.type_ != SPA_DATA_DmaBuf || data.fd < 0 || data.chunk.is_null() {
        return None;
    }
    // SAFETY: `chunk` no es nulo y pertenece a esta metadata PipeWire.
    let chunk = unsafe { &*data.chunk };
    if chunk.stride <= 0 || chunk.size == 0 {
        return None;
    }
    let device = dmabuf_device(user_data)?;
    let fd = duplicate_fd(data.fd as i32)?;
    let offset = data.mapoffset as u64 + chunk.offset as u64;
    match crate::dmabuf::import_packed_texture(
        &device,
        fd,
        width,
        height,
        packed,
        user_data.format.modifier as u64,
        chunk.stride as u64,
        offset,
    ) {
        Ok(texture) => {
            let frame = PixelBuffer::from_gpu_bgra_texture(width, height, ColorMatrix::Bt601, texture)?;
            log::info!("PipeWire: DMA-BUF importado en Vulkan sin copia CPU");
            Some(frame)
        }
        Err(error) => {
            user_data.dmabuf_import_failed = true;
            log::warn!("PipeWire: DMA-BUF Vulkan no disponible, se usa copia CPU: {error}");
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
    let format = user_data.format.format;
    let spa_buffer = &*(*buffer).buffer;
    if spa_buffer.n_datas == 0 || spa_buffer.datas.is_null() {
        return None;
    }
    if let Some(frame) = import_dmabuf_frame(user_data, spa_buffer, width, height, format) {
        return Some(frame);
    }
    if user_data.pool.is_none() {
        user_data.pool = BufferPool::new(width, height, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601);
    }
    let pool = user_data.pool.as_ref()?;
    if spa_buffer.n_datas == 1
        && matches!(
            format,
            SPA_VIDEO_FORMAT_BGRx | SPA_VIDEO_FORMAT_BGRA | SPA_VIDEO_FORMAT_RGBx | SPA_VIDEO_FORMAT_RGBA
        )
        && let Some((mapping, stride)) = map_data(spa_buffer.datas)
    {
        return convert_packed_rgba_slice(mapping.as_slice(), stride, width, height, pool, format);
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
    if src_stride == 0 {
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

fn bt601_y(r: u8, g: u8, b: u8) -> u8 {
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

fn convert_packed_rgba(planes: &[(Vec<u8>, i32)], width: u32, height: u32, pool: &BufferPool, format: spa_video_format) -> Option<PixelBuffer> {
    let (src, stride) = planes.first()?;
    convert_packed_rgba_slice(src, *stride, width, height, pool, format)
}

fn convert_packed_rgba_slice(src: &[u8], stride: i32, width: u32, height: u32, pool: &BufferPool, format: spa_video_format) -> Option<PixelBuffer> {
    let (w, h) = (width as usize, height as usize);
    let stride = stride.max((w * 4) as i32) as usize;
    // Nombres SPA en orden de bytes en memoria para los formatos little-endian habituales.
    let rgb_order = matches!(format, SPA_VIDEO_FORMAT_RGBx | SPA_VIDEO_FORMAT_RGBA);
    let mut out = pool.next_mut()?;
    {
        let mut lock = out.lock()?;
        let (y_plane, uv_plane) = lock.two_planes_mut()?;
        for y in 0..h {
            let start = y * stride;
            if start + w * 4 > src.len() { break; }
            let row = &src[start..start + w * 4];
            let dst_y = &mut y_plane.data[y * y_plane.stride..y * y_plane.stride + w];
            let write_uv = y % 2 == 0;
            let cy = y / 2;
            for x in 0..w {
                let px = &row[x * 4..x * 4 + 4];
                let (r, g, b) = if rgb_order {
                    (px[0], px[1], px[2])
                } else {
                    (px[2], px[1], px[0])
                };
                dst_y[x] = bt601_y(r, g, b);
                if write_uv && x % 2 == 0 {
                    let cx = x / 2;
                    let dst_uv = &mut uv_plane.data[cy * uv_plane.stride..cy * uv_plane.stride + w];
                    dst_uv[cx * 2] = bt601_cb(r, g, b);
                    dst_uv[cx * 2 + 1] = bt601_cr(r, g, b);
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
        let pod = video_enum_format_pod(false);
        assert_eq!(pod.len() % 8, 0);
        assert_eq!(u32::from_ne_bytes(pod[0..4].try_into().unwrap()) as usize + 8, pod.len());
        assert_eq!(u32::from_ne_bytes(pod[4..8].try_into().unwrap()), SPA_TYPE_Object);
        assert_eq!(u32::from_ne_bytes(pod[8..12].try_into().unwrap()), SPA_TYPE_OBJECT_Format);
        assert_eq!(u32::from_ne_bytes(pod[12..16].try_into().unwrap()), SPA_PARAM_EnumFormat);
    }

    #[test]
    fn dmabuf_enum_format_adds_linear_modifier() {
        let without = video_enum_format_pod(false);
        let with = video_enum_format_pod(true);
        assert!(with.len() > without.len());
        assert_eq!(with.len() % 8, 0);
        let key = SPA_FORMAT_VIDEO_modifier.to_ne_bytes();
        assert!(with.windows(key.len()).any(|window| window == key));
    }

    #[test]
    fn packed_bgra_conversion_writes_bt601_nv12() {
        let pool = BufferPool::new(2, 2, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601).unwrap();
        // Un píxel rojo puro en memoria B,G,R,X.
        let src = vec![0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0];
        let frame = convert_packed_rgba_slice(&src, 8, 2, 2, &pool, SPA_VIDEO_FORMAT_BGRA).unwrap();
        let lock = frame.lock_read().unwrap();
        let y = lock.plane(0).unwrap();
        let uv = lock.plane(1).unwrap();
        assert!((81..=83).contains(&y.row(0, 2)[0]));
        assert!((89..=91).contains(&uv.row(0, 2)[0]));
        assert!((239..=241).contains(&uv.row(0, 2)[1]));
    }
}
