// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The Constellation's GPU field: a host process (`--constellation-host`) draws the bars with
//! Direct3D 11 shaders into a texture shared with this process, and the field draws that texture
//! as a surface instead of painting the bars itself.
//!
//! The host is started the first time the Constellation has something to show, and kept for the
//! pane's life: moving around the field sends the bars and the view; a frame is asked for each
//! time the field is drawn. When the host cannot start (another system, no adapter, a build
//! without the renderer) the field falls back to the painted one, so the view always works.

use std::io::{BufRead as _, BufWriter, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use gpui::SharedTexture;
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

/// The shared texture's width in pixels.
pub(super) const WIDTH: u32 = 1280;
/// The shared texture's height in pixels.
pub(super) const HEIGHT: u32 = 800;

/// One bar, as the host takes it: position on the lattice, height, colour.
pub(super) struct HostBar {
    pub(super) x: f32,
    pub(super) z: f32,
    pub(super) height: f32,
    pub(super) color: gpui::Rgba,
}

/// The host, once it has opened the texture: the surface the field draws and the pipes to it.
pub(crate) struct ConstellationGpu {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    /// Read on demand: every reply the host sends carries the id of the request it answers.
    stdout: std::io::BufReader<ChildStdout>,
    next_id: u64,
    texture: SharedTexture,
    width: u32,
    height: u32,
    /// The bars last sent, so a new field is only sent when it changed.
    sent_bars: Vec<(u32, u32, u32, u32, u32, u32, u32)>,
    /// The view last sent (yaw, pitch), as bits, so a turn is only sent when it changed.
    sent_view: Option<(u32, u32)>,
    /// The host has stopped answering: the field falls back to painting.
    dead: bool,
}

/// The adapter Arke's window renders with, as the host needs it: `0` when nothing has drawn yet,
/// which makes the host fail cleanly and the field fall back to painting.
fn adapter_luid() -> u64 {
    #[cfg(windows)]
    {
        gpui_windows::adapter_luid().unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// What the host sends back: `{"id":n,"open":{"handle":h,"width":w,"height":h}}` for an open,
/// `{"id":n,"drawn":true}` for a frame, `{"id":n,"error":"..."}` for a refusal.
#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    open: Option<OpenReply>,
    #[serde(default)]
    drawn: Option<bool>,
    #[serde(default)]
    error: Option<String>,
}

/// The host's answer to `open`.
#[derive(Deserialize)]
struct OpenReply {
    handle: u64,
    width: u32,
    height: u32,
}

impl ConstellationGpu {
    /// Starts the host and has it make the shared texture.
    pub(super) fn start(width: u32, height: u32) -> Option<Self> {
        let exe = crate::paths::own_exe().ok()?;
        let adapter = crate::explorer::view::constellation_gpu::adapter_luid();
        let mut child = Command::new(exe)
            .arg(crate::constellation_host::HOST_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut gpu = Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: std::io::BufReader::new(stdout),
            next_id: 1,
            texture: SharedTexture {
                id: 1,
                handles: Arc::from([0u64]),
                current: Arc::new(AtomicUsize::new(0)),
                width,
                height,
            },
            width,
            height,
            sent_bars: Vec::new(),
            sent_view: None,
            dead: false,
        };
        let open = format!(
            "{{\"id\":{},\"open\":{{\"adapter_luid\":{adapter},\"arke_pid\":{},\"width\":{width},\"height\":{height}}}}}\n",
            gpu.next_id,
            std::process::id()
        );
        gpu.next_id += 1;
        let reply = gpu.send_and_read(&open)?;
        if let Some(error) = reply.error {
            log::warn!("constellation host: {error}");
            return None;
        }
        let opened = reply.open?;
        let handle = opened.handle;
        let width = opened.width;
        let height = opened.height;
        gpu.width = width;
        gpu.height = height;
        gpu.texture = SharedTexture {
            id: 1,
            handles: Arc::from([handle]),
            current: Arc::new(AtomicUsize::new(0)),
            width,
            height,
        };
        Some(gpu)
    }

    /// The texture the host draws the field into.
    pub(super) fn texture(&self) -> SharedTexture {
        self.texture.clone()
    }

    /// Whether the host is still drawing.
    pub(super) fn alive(&self) -> bool {
        !self.dead
    }

    /// The field's bars: sent to the host only when they changed.
    pub(super) fn set_bars(&mut self, bars: &[HostBar]) {
        let key: Vec<(u32, u32, u32, u32, u32, u32, u32)> = bars
            .iter()
            .map(|b| {
                (
                    b.x.to_bits(),
                    b.z.to_bits(),
                    b.height.to_bits(),
                    b.color.r.to_bits(),
                    b.color.g.to_bits(),
                    b.color.b.to_bits(),
                    0,
                )
            })
            .collect();
        if key == self.sent_bars {
            return;
        }
        self.sent_bars = key;
        let mut line = String::from("{\"id\":");
        line.push_str(&self.next_id.to_string());
        line.push_str(",\"bars\":[");
        for (ix, b) in bars.iter().enumerate() {
            if ix > 0 {
                line.push(',');
            }
            line.push_str(&format!(
                "[{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}]",
                b.x,
                b.z,
                b.height,
                b.color.r,
                b.color.g,
                b.color.b
            ));
        }
        line.push_str("]}\n");
        self.next_id += 1;
        self.send(&line);
    }

    /// Turns the field: sent only when the view changed.
    pub(super) fn set_view(&mut self, yaw: f32, pitch: f32) {
        let key = (yaw.to_bits(), pitch.to_bits());
        if self.sent_view == Some(key) {
            return;
        }
        self.sent_view = Some(key);
        let line = format!(
            "{{\"id\":{},\"view\":[{yaw:.4},{pitch:.4}]}}\n",
            self.next_id
        );
        self.next_id += 1;
        self.send(&line);
    }

    /// Has the host draw one frame at `t` seconds and waits for it: the field is drawn on this
    /// thread, and the frame is on the texture before the surface is painted.
    pub(super) fn frame(&mut self, t: f32) {
        if self.dead {
            return;
        }
        let line = format!("{{\"id\":{},\"frame\":{t:.4}}}\n", self.next_id);
        self.next_id += 1;
        match self.send_and_read(&line) {
            Some(reply) if reply.drawn == Some(true) => {}
            Some(reply) => {
                if let Some(error) = reply.error {
                    log::warn!("constellation host: {error}");
                }
                self.dead = true;
            }
            None => self.dead = true,
        }
    }

    fn send(&mut self, line: &str) {
        if self.dead {
            return;
        }
        if self.stdin.write_all(line.as_bytes()).is_err() || self.stdin.flush().is_err() {
            self.dead = true;
        }
    }

    fn send_and_read(&mut self, line: &str) -> Option<Reply> {
        if self.stdin.write_all(line.as_bytes()).is_err() || self.stdin.flush().is_err() {
            self.dead = true;
            return None;
        }
        let mut reply = String::new();
        if self.stdout.read_line(&mut reply).ok()? == 0 {
            self.dead = true;
            return None;
        }
        match serde_json::from_str::<Reply>(&reply) {
            Ok(reply) => Some(reply),
            Err(e) => {
                log::warn!("constellation host: unreadable reply ({e})");
                self.dead = true;
                None
            }
        }
    }
}

impl Drop for ConstellationGpu {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"id\":0,\"quit\":true}\n");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
