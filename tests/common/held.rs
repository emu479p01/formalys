//! Holds the next script check of an instance until the test lets it go.
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Held {
    started: Receiver<()>,
    pub release: Sender<()>,
}

impl Held {
    pub fn next_check(dir: &std::path::Path) -> Self {
        let (started_in, started) = channel();
        let (release, release_in) = channel::<()>();
        let once = Arc::new(Mutex::new(Some((started_in, release_in))));
        formalys::js::test_seam::on_check(dir, move || {
            let first = once.lock().unwrap().take();
            if let Some((started, release)) = first {
                started.send(()).unwrap();
                let _ = release.recv_timeout(Duration::from_secs(30));
            }
        });
        Self { started, release }
    }

    pub async fn wait(&self) {
        for _ in 0..3000 {
            if self.started.try_recv().is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no script check started");
    }
}
