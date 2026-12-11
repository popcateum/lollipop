use lollipop_node_manager::{ManagerClient, Role};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use tauri::ipc::Channel;
use tokio::{sync::oneshot, time::Duration};

#[derive(Default)]
pub struct LogStreams {
    next: AtomicU64,
    active: Mutex<HashMap<u64, (Role, oneshot::Sender<()>)>>,
}
impl LogStreams {
    pub fn subscribe(&self, client: ManagerClient, role: Role, out: Channel<Vec<String>>) -> u64 {
        let (stop, mut stopped) = oneshot::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        // The combined view subscribes to three roles. Replace only a stale subscription for this role,
        // even when an interrupted JS navigation could not unsubscribe.
        let mut active = self.active.lock().unwrap();
        active.retain(|_, (subscribed, _)| *subscribed != role);
        active.insert(id, (role, stop));
        tauri::async_runtime::spawn(async move {
            let mut prev = None;
            loop {
                let snapshot = tokio::select! {
                    _ = &mut stopped => return,
                    reply = client.logs(role, 200) => reply,
                };
                if let Ok(lines) = snapshot {
                    if prev.as_ref() != Some(&lines) {
                        if out.send(lines.clone()).is_err() {
                            break;
                        }
                        prev = Some(lines);
                    }
                }
                tokio::select! { _ = &mut stopped => return, _ = tokio::time::sleep(Duration::from_millis(750)) => {} }
            }
        });
        id
    }
    pub fn remove(&self, id: u64) {
        self.active.lock().unwrap().remove(&id);
    }
    pub fn clear(&self) {
        self.active.lock().unwrap().clear();
    }
}
