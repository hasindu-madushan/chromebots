use crate::agents::AgentDriver;
use std::collections::HashMap;
use tokio::sync::Mutex;

pub struct Session {
    pub driver: Box<dyn AgentDriver>,
}

// ponytail: one global lock — phase 1 is a single session; per-session locks
// if we ever run several agents side by side.
#[derive(Default)]
pub struct SessionStore {
    map: Mutex<HashMap<String, Session>>,
    counter: std::sync::atomic::AtomicU64,
}

impl SessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn insert(&self, session: Session) -> String {
        let n = self
            .counter
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("s{n}-{}", std::process::id());
        self.map.lock().await.insert(id.clone(), session);
        id
    }

    /// Lock the map and run a driver op inline in the caller (borrows stay
    /// inside the caller's async fn — no HRTB gymnastics needed).
    pub async fn lock(&self) -> tokio::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.map.lock().await
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let session = self.map.lock().await.remove(id);
        match session {
            Some(s) => s.driver.shutdown().await,
            None => Err(format!("no session '{id}'")),
        }
    }
}
