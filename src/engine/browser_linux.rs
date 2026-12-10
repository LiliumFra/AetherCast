//! Fuente de navegador en Linux.
//!
//! WKWebView offscreen es específico de macOS. El destino previsto es WebKitGTK
//! o CEF offscreen tras `crates/platform::browser_linux`; mientras tanto este
//! módulo mantiene el contrato del engine sin crear frames falsos.

use super::capture::FrameSlot;
use crate::config::BrowserSource;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct BrowserCapture {
    stop: Arc<AtomicBool>,
}

impl BrowserCapture {
    pub fn start(source: &BrowserSource, _slot: Arc<FrameSlot>, _active: Arc<AtomicBool>) -> Self {
        log::warn!("Fuente de navegador en Linux aún no implementada (WebKitGTK/CEF): {}", source.url);
        Self { stop: Arc::new(AtomicBool::new(false)) }
    }
}

impl Drop for BrowserCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
