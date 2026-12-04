use std::time::{Duration, Instant};

const TOAST_TTL: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
pub enum ToastLevel {
    Info,
    Warn,
}

pub struct Toast {
    pub level: ToastLevel,
    pub message: String,
    created_at: Instant,
}

impl Toast {
    pub fn info(message: impl Into<String>) -> Self {
        Self {
            level: ToastLevel::Info,
            message: message.into(),
            created_at: Instant::now(),
        }
    }

    pub fn warn(message: impl Into<String>) -> Self {
        Self {
            level: ToastLevel::Warn,
            message: message.into(),
            created_at: Instant::now(),
        }
    }

    pub fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= TOAST_TTL
    }
}
