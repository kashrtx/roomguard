use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Clip {
    pub samples: Arc<[f32]>,
    pub rate: u32,
}

pub enum Command {
    Device(Option<String>),
    Record(Instant),
    Stop(Instant),
    Test(Option<String>),
    Cancel,
}

pub const MAX_SECONDS: u64 = 150;
pub type Result = std::result::Result<Clip, String>;
