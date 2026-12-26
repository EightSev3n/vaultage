// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! The Constellation's GPU host: `arke.exe --constellation-host`.
//!
//! The field of bars is drawn by Direct3D 11 shaders in this process (`crates/platform/src/
//! windows/constellation.rs`) into a texture shared with Arke's window, which GPUI draws as a
//! surface, the way it draws a video's frames. Arke speaks to it over its standard input and
//! output, one JSON object per line:
//!
//! - Arke sends `{"id":n,"open":{...}}` first: the adapter, Arke's process id and the texture's
//!   size. The host answers `{"id":n,"open":{"handle":h,"width":w,"height":h}}`.
//! - `{"id":n,"bars":[[x,z,height,r,g,b],...]}` replaces the field.
//! - `{"id":n,"view":[yaw,pitch]}` turns it.
//! - `{"id":n,"frame":t}` draws one frame at `t` seconds; the host answers `{"id":n,"drawn":true}`
//!   when the texture holds it.
//!
//! The host draws a frame for every `frame` it is asked for, and nothing when Arke stops asking.

use std::io::{BufRead as _, Write as _};

use serde::{Deserialize, Serialize};

/// The argument that starts this host.
pub(crate) const HOST_ARG: &str = "--constellation-host";

/// One message from Arke.
#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(default)]
    open: Option<OpenRequest>,
    #[serde(default)]
    bars: Option<Vec<[f32; 6]>>,
    #[serde(default)]
    view: Option<[f32; 2]>,
    #[serde(default)]
    frame: Option<f32>,
    #[serde(default)]
    quit: bool,
}

/// What the host needs to start: which adapter, which process to hand the texture to, and how
/// big the field is.
#[derive(Deserialize, Clone, Copy)]
pub(crate) struct OpenRequest {
    pub(crate) adapter_luid: u64,
    pub(crate) arke_pid: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// What the host answers to `open`.
#[derive(Serialize)]
struct OpenReply {
    handle: u64,
    width: u32,
    height: u32,
}

/// What the host answers to a request that draws or fails.
#[derive(Serialize)]
struct Reply {
    id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    open: Option<OpenReply>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drawn: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Runs the host until Arke closes its input: one line in, one line out.
pub(crate) fn run() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    #[cfg(all(windows, not(test)))]
    let mut host: Option<crate::platform::sys::ConstellationHost> = None;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Request>(&line) else {
            log::warn!("{HOST_ARG}: unreadable request");
            continue;
        };
        if request.quit {
            break;
        }
        let reply = serve(&mut host, &request);
        if serde_json::to_writer(&mut stdout, &reply).is_ok() {
            let _ = stdout.write_all(b"\n");
            let _ = stdout.flush();
        }
    }
}

#[cfg(all(windows, not(test)))]
type HostSlot = Option<crate::platform::sys::ConstellationHost>;

/// Carries out one request against the host's renderer.
#[cfg(all(windows, not(test)))]
fn serve(host: &mut HostSlot, request: &Request) -> Reply {
    use crate::platform::sys::ConstellationBar as Bar;
    let id = request.id;
    if let Some(open) = request.open {
        match crate::platform::sys::ConstellationHost::open(
            open.adapter_luid,
            open.arke_pid,
            open.width,
            open.height,
        ) {
            Ok(new_host) => {
                *host = Some(new_host);
                let opened = host.as_ref().unwrap();
                return Reply {
                    id,
                    open: Some(OpenReply {
                        handle: opened.handle(),
                        width: opened.width(),
                        height: opened.height(),
                    }),
                    drawn: None,
                    error: None,
                };
            }
            Err(e) => {
                *host = None;
                return Reply {
                    id,
                    open: None,
                    drawn: None,
                    error: Some(e.to_string()),
                };
            }
        }
    }
    let Some(host) = host.as_mut() else {
        return Reply {
            id,
            open: None,
            drawn: None,
            error: Some("no host open".into()),
        };
    };
    if let Some(bars) = &request.bars {
        let bars: Vec<Bar> = bars
            .iter()
            .map(|b| Bar {
                x: b[0],
                z: b[1],
                height: b[2],
                r: b[3],
                g: b[4],
                b: b[5],
            })
            .collect();
        host.set_bars(&bars);
    }
    if let Some(view) = request.view {
        host.set_view(view[0], view[1]);
    }
    if let Some(t) = request.frame {
        return match host.draw(t) {
            Ok(()) => Reply {
                id,
                open: None,
                drawn: Some(true),
                error: None,
            },
            Err(e) => Reply {
                id,
                open: None,
                drawn: Some(false),
                error: Some(e.to_string()),
            },
        };
    }
    Reply {
        id,
        open: None,
        drawn: None,
        error: None,
    }
}

/// No host on this system: every request is refused, so Arke falls back to the drawn field.
#[cfg(not(all(windows, not(test))))]
fn serve(_host: &mut (), request: &Request) -> Reply {
    Reply {
        id: request.id,
        open: None,
        drawn: None,
        error: Some("no GPU host here".into()),
    }
}

/// Runs the host on the current thread; used by `--constellation-host` (see `child_hosts.rs`).
pub(crate) fn run_host() -> bool {
    if std::env::args_os().nth(1).is_none_or(|a| a != HOST_ARG) {
        return false;
    }
    run();
    true
}
