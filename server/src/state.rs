use crate::auth_limits::AuthLimits;
use crate::config::Config;
use crate::llm::Llm;
use crate::speech::Speech;
use crate::tts::Tts;
use lingo_core::Lang;
use lingo_core::outline::Course;
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub cfg: Arc<Config>,
    pub courses: Arc<HashMap<Lang, Course>>,
    pub llm: Option<Llm>,
    pub tts: Option<Tts>,
    pub speech: Option<Speech>,
    /// Lesson keys currently being generated (see `content::Claim`).
    pub inflight: Arc<Mutex<HashSet<String>>>,
    pub gen_permits: Arc<Semaphore>,
    pub auth_limits: Arc<AuthLimits>,
}
