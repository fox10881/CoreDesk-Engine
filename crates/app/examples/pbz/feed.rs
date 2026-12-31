//! Read-only subset adapted from rustyfiles v1.2.2 rf-win/src/toasts/listener.rs.
//! MIT, Copyright (c) 2026 Özer Güzel. See third_party/rustyfiles/LICENSE.
use coredesk_platform::{com::MtaGuard, shell};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
use windows::UI::Notifications::{
    Management::{UserNotificationListener, UserNotificationListenerAccessStatus},
    NotificationKinds,
};

#[derive(PartialEq)]
pub struct Item {
    pub source: String,
    pub created: i64,
    pub title: String,
    pub detail: String,
    pub path: Option<PathBuf>,
}

fn collect(dir: &Path, items: &mut Vec<Item>, depth: usize) {
    let Ok(entries) = dir.read_dir() else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth < 8 {
            collect(&path, items, depth + 1);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            items.push(Item {
                source: String::new(),
                created: 0,
                title: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                detail: String::new(),
                path: Some(path),
            });
        }
    }
}

fn shortcuts() -> Vec<Item> {
    let mut items = vec![];
    for root in [
        shell::roaming_appdata(),
        std::env::var_os("ProgramData").map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    {
        collect(
            &root.join("Microsoft/Windows/Start Menu/Programs"),
            &mut items,
            0,
        );
    }
    items.sort_by_cached_key(|i| i.title.to_lowercase());
    items.dedup_by(|a, b| a.title == b.title);
    items
}

fn notifications() -> Result<Vec<Item>, &'static str> {
    let listener =
        UserNotificationListener::Current().map_err(|_| "Notification service unavailable")?;
    if listener.GetAccessStatus().ok() != Some(UserNotificationListenerAccessStatus::Allowed) {
        return Err("Notification access is off in Windows");
    }
    let list = listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .and_then(|op| op.join())
        .map_err(|_| "Could not read notifications")?;
    let mut rows = vec![];
    for i in 0..list.Size().unwrap_or(0) {
        let Ok(n) = list.GetAt(i) else { continue };
        let app = n
            .AppInfo()
            .and_then(|a| a.DisplayInfo())
            .and_then(|d| d.DisplayName())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let Ok(elements) = n
            .Notification()
            .and_then(|n| n.Visual())
            .and_then(|v| v.GetBinding(&windows::core::HSTRING::from("ToastGeneric")))
            .and_then(|b| b.GetTextElements())
        else {
            continue;
        };
        let mut texts = (0..elements.Size().unwrap_or(0))
            .filter_map(|j| elements.GetAt(j).and_then(|t| t.Text()).ok())
            .map(|t| t.to_string());
        let title = texts.next().unwrap_or_default();
        let detail = texts.collect::<Vec<_>>().join(" ");
        let time = n.CreationTime().map(|t| t.UniversalTime).unwrap_or(0);
        rows.push((
            time,
            Item {
                source: app,
                created: time,
                title,
                detail,
                path: None,
            },
        ));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    Ok(rows.into_iter().map(|(_, r)| r).collect())
}

pub type Data = Result<Vec<Item>, &'static str>;
pub struct Feed {
    pub data: mpsc::Receiver<Data>,
    _stop: mpsc::Sender<()>,
}

pub fn watch(start: bool) -> Feed {
    let (tx, data) = mpsc::sync_channel(1);
    let (stop, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok(_com) = MtaGuard::init() else { return };
        if start {
            let _ = tx.send(Ok(shortcuts()));
            return;
        }
        loop {
            if tx.send(notifications()).is_err() {
                break;
            }
            if !matches!(
                rx.recv_timeout(Duration::from_secs(2)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                break;
            }
        }
    });
    Feed { data, _stop: stop }
}

// Never call shell icon providers inside a Direct2D drawing session. A single
// worker returns pixels in small batches, and exits when the panel closes.
pub struct Icons {
    requests: mpsc::Sender<PathBuf>,
    ready: mpsc::Receiver<(PathBuf, Option<shell::ShellImage>)>,
    pending: std::collections::HashSet<PathBuf>,
}

impl Icons {
    pub fn new(px: u32) -> Self {
        let (requests, work) = mpsc::channel::<PathBuf>();
        let (done, ready) = mpsc::sync_channel(24);
        // A slow namespace shortcut must not block all other visible tiles.
        let work = std::sync::Arc::new(std::sync::Mutex::new(work));
        for _ in 0..4 {
            let work = work.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                let Ok(_com) = coredesk_platform::com::OleGuard::init() else {
                    return;
                };
                loop {
                    let next = work.lock().unwrap().recv();
                    let Ok(path) = next else { break };
                    let image = shell::shortcut_target(&path)
                        .filter(|t| Path::new(t).is_absolute())
                        .and_then(|t| shell::shell_image(Path::new(&t), px, true).ok())
                        .or_else(|| shell::shell_image(&path, px, true).ok());
                    if done.send((path, image)).is_err() {
                        break;
                    }
                }
            });
        }
        Self {
            requests,
            ready,
            pending: Default::default(),
        }
    }

    pub fn request(&mut self, path: &Path) {
        if !self.pending.contains(path) && self.requests.send(path.to_owned()).is_ok() {
            self.pending.insert(path.to_owned());
        }
    }

    pub fn receive(&mut self) -> Vec<(PathBuf, Option<shell::ShellImage>)> {
        let batch: Vec<_> = self.ready.try_iter().take(24).collect();
        for (path, _) in &batch {
            self.pending.remove(path);
        }
        batch
    }
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }
}
