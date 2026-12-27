//! mdm-core: job model, SQLite queue, engine trait, event bus.

#![forbid(unsafe_code)]

mod config;
mod db;
mod deliver;
mod engine;
mod error;
mod events;
mod model;
mod parts;
mod queue;
mod same;
mod security;

pub use config::{config_path, data_dir, ensure_dir, load_config, parse_speed, save_config, Config, WIDGET_SHAPES};
pub use engine::{bin_path, find_bin, find_js_runtime, is_dir_writable, Engine, EngineCtx, JobDone, JobError, ResolveInfo, RunnerMsg, RunnerRx, RunnerTx};
pub use error::{Error, Result};
pub use events::{Event, EventRx, EventTx};
pub use model::{now_millis, category_for, category_for_with_title, EngineKind, Job, JobKind, JobPatch, JobState};
pub use db::{Db, Place};
pub use parts::{Part, Parts};
pub use queue::{NewJobReq, Queue};
pub use security::{
    cookie_file, is_socks_proxy, load_or_create_token, normalize_proxy, normalize_url,
    safe_file_name, token_path, write_private,
};

pub const APP_NAME: &str = "mdm";
