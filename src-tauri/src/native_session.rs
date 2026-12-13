//! The TLS probe owns the QUIC destination and certificate. Closing its
//! loopback tunnel cancels pending handshakes and every stream it owns.
use crate::tunnel::Tunnels;
use invid_engine::{
    session::{self, Input},
    transport::Transport,
};
use tauri::async_runtime::JoinHandle;
use tauri::ipc::Channel;
use tokio::sync::mpsc;

pub type TextGroups = std::sync::Arc<std::sync::Mutex<invid_engine::text::Groups>>;

pub struct Session {
    pub text: TextGroups,
    pub local: mpsc::Sender<Input>,
    #[cfg(windows)]
    pub capture: mpsc::Sender<invid_engine::share::Capture>,
    queues: [mpsc::Sender<String>; 2],
    task: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort()
    }
}

impl Session {
    pub fn send(&self, record: String, text: bool, local: bool) -> Result<(), String> {
        if record.len() > 1048576 {
            return Err("Record too large".into());
        }
        let frame: serde_json::Value =
            serde_json::from_str(&record).map_err(|_| "Invalid command")?;
        let op = frame["op"].as_str().ok_or("Missing operation")?;
        if local != op.starts_with("local.")
            || (!local && (frame.get("secret").is_some() || frame.get("credential").is_some()))
        {
            return Err("Invalid command destination".into());
        }
        // The WebView closes the connection only on "closed"; a busy queue
        // drops this one record.
        let state = |full: bool| (if full { "Native connection busy" } else { "Native connection closed" }).to_owned();
        if local {
            return self
                .local
                .try_send(Input::Local(record))
                .map_err(|e| state(matches!(e, mpsc::error::TrySendError::Full(_))));
        }
        self.queues[usize::from(text)]
            .try_send(record)
            .map_err(|e| state(matches!(e, mpsc::error::TrySendError::Full(_))))
    }

    pub fn start(
        host: String,
        addr: std::net::SocketAddr,
        verifier: std::sync::Arc<dyn rustls::client::danger::ServerCertVerifier>,
        ticket: String,
        events: Channel<Option<String>>,
    ) -> Self {
        // Room for bursts (startup prepares, history pages, settings changes
        // while devices open) so a full queue is rare and never fatal.
        let (control, control_rx) = mpsc::channel(256);
        let (text, text_rx) = mpsc::channel(256);
        let (local, rx) = mpsc::channel(1024);
        let (_capture, frames) = mpsc::channel(8);
        let queue = local.clone();
        let outbound = control.clone();
        let task = tauri::async_runtime::spawn(async move {
            let result: invid_engine::groups::Result<()> = async {
                let mut link = Transport::open(addr, &host, verifier, ticket.into()).await?;
                let receive = |data: String| -> invid_engine::groups::Result<()> {
                    let value: serde_json::Value = serde_json::from_str(&data)?;
                    let event = value["event"].as_str().unwrap_or("");
                    if event.starts_with("native.") {
                        return Err("reserved event".into());
                    }
                    // A refused group request fails only that generation; the
                    // server retries with a fresh roster.
                    if value["re"] == "native" {
                        return Ok(())
                    }
                    if matches!(event, "transport.stats" | "voice.roster" | "voice.grant" | "voice.welcome" | "voice.packages") {
                        // A stalled worker misses this record; the server's
                        // stage timeout then retries the group.
                        if let Err(mpsc::error::TrySendError::Closed(_)) = queue.try_send(Input::Server(value)) {
                            return Err("voice worker stopped".into());
                        }
                    }
                    Ok(events.send(Some(data))?)
                };
                let activity = events.clone();
                let voice = session::run(link.connection.clone(), rx, frames, queue.clone(), outbound, move |value| {
                    let _ = activity.send(Some(value.to_string()));
                });
                tokio::select! {
                    result = voice => result,
                    result = Transport::records(&mut link.send, &mut link.recv, control_rx, receive) => result,
                    result = Transport::records(&mut link.text_send, &mut link.text_recv, text_rx, receive) => result,
                }
            }.await;
            drop(result);
            let _ = events.send(None);
        });
        Self {
            text: TextGroups::default(),
            local,
            #[cfg(windows)]
            capture: _capture,
            queues: [control, text],
            task,
        }
    }
}

#[tauri::command]
pub fn voice_native_open(
    window: tauri::WebviewWindow,
    tunnels: tauri::State<'_, Tunnels>,
    port: u16,
    ticket: String,
    events: Channel<Option<String>>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window can use native voice".into());
    }
    tunnels.native_open(port, ticket, events)
}

#[tauri::command]
pub fn voice_native_send(
    window: tauri::WebviewWindow,
    tunnels: tauri::State<'_, Tunnels>,
    port: u16,
    record: String,
    text: bool,
    local: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window can use native voice".into());
    }
    tunnels.native_send(port, record, text, local)
}

#[cfg(windows)]
#[tauri::command]
pub async fn voice_native_devices(
    window: tauri::WebviewWindow,
) -> Result<Vec<(String, String, bool)>, String> {
    if window.label() != "main" {
        return Err("Only the main window can use native voice".into());
    }
    tokio::task::spawn_blocking(|| {
        invid_engine::endpoints()
            .map(|items| {
                items
                    .into_iter()
                    .map(|item| (item.id, item.label, item.capture))
                    .collect()
            })
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn voice_native_text(
    window: tauri::WebviewWindow,
    tunnels: tauri::State<'_, Tunnels>,
    port: u16,
    command: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if window.label() != "main" {
        return Err("Only the main window can use native voice".into());
    }
    let groups = tunnels.native_text(port)?;
    tokio::task::spawn_blocking(move || {
        groups
            .lock()
            .map_err(|_| "Text worker stopped".to_owned())?
            .handle(command)
            .map_err(|_| "Could not verify the encrypted text group.".to_owned())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(windows)]
#[tauri::command]
pub fn voice_native_surface(
    tunnels: tauri::State<'_, Tunnels>,
    window: tauri::WebviewWindow,
    port: u16,
    user: u64,
    rect: Option<[i32; 4]>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window can show a share".into());
    }
    let parent = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
    let surface = rect.map(|[x, y, width, height]| invid_engine::video::Surface {
        parent,
        x,
        y,
        width,
        height,
    });
    tunnels
        .native_input(port)?
        .try_send(Input::Surface(user, surface))
        .map_err(|_| "Share unavailable".into())
}

#[derive(Default)]
pub struct Monitor {
    #[cfg(windows)]
    active: std::sync::Mutex<
        Option<(
            String,
            std::sync::mpsc::SyncSender<invid_engine::monitor::Options>,
        )>,
    >,
}

#[cfg(windows)]
#[tauri::command]
pub fn voice_monitor_start(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Monitor>,
    id: String,
    options: Option<invid_engine::monitor::Options>,
    events: Channel<Option<(bool, bool, f32)>>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window can test devices".into());
    }
    let mut current = state.active.lock().map_err(|_| "Monitor unavailable")?;
    {
        let options = options.ok_or("Missing microphone settings")?;
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        std::thread::Builder::new()
            .name("invid-monitor".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                if invid_engine::monitor::run(options, rx, |talk, open, rms| {
                    events.send(Some((talk, open, rms))).is_ok()
                })
                .is_err()
                {
                    let _ = events.send(None);
                }
            })
            .map_err(|error| error.to_string())?;
        *current = Some((id, tx));
    }
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
pub fn voice_monitor(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Monitor>,
    id: String,
    options: Option<invid_engine::monitor::Options>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main window can test devices".into());
    }
    let mut current = state.active.lock().map_err(|_| "Monitor unavailable")?;
    if let Some((owner, tx)) = current.as_ref()
        && owner == &id
    {
        if let Some(options) = options {
            tx.try_send(options).map_err(|_| "Monitor busy")?;
        } else {
            *current = None;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn voice_identity(
    window: tauri::WebviewWindow,
    request: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if window.label() != "main" {
        return Err("Only the main window can access device keys".into());
    }
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || {
        invid_engine::identity::handle(request).map_err(|error| {
            if error.is::<invid_engine::identity::Unprotected>() {
                "Cannot access this device key. Sign in with the original Windows profile.".to_string()
            } else {
                "This device key could not be used.".to_string()
            }
        })
    })
    .await
    .map_err(|_| "Device operation failed".to_string())?;
    #[cfg(not(windows))]
    {
        let _ = request;
        Err("Windows profile required".into())
    }
}
