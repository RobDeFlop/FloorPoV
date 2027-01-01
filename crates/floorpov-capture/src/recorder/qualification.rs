//! Desktop fixtures use the real writer and handoff paths with synthetic media.
pub use super::clocked::{
    finish_attempt, finish_tracks, finish_window_drain, frame_index, join, pcm_blocks,
    sample_index, spawn_writer, write_black, write_pcm, BlackWriter, ClockedVideo, Fault,
    Injection,
};
use super::*;

impl Plan {
    pub fn visible_warning(&self) -> Option<&'static str> {
        self.writer.visible_warning()
    }

    pub fn inject(&mut self, fault: Injection) {
        self.fault = fault;
    }
}

pub fn fallback_plan(audio: Option<&'static str>) -> Plan {
    direct_plan(Writer::Previous, vec!["libx264"], 60, audio)
}

pub fn fallback_video(
    options: &CaptureOptions,
    plan: &mut Plan,
    control: &mut impl CaptureControl,
) -> Result<ClockedVideo, crate::MediaError> {
    options.clocked_video(plan, control, &mut Vec::new())
}

pub fn start_clocked<C: CaptureControl>(
    options: &CaptureOptions,
    plan: &mut Plan,
    control: &mut C,
) -> Result<(), C::Error> {
    options.record_clocked(PathBuf::new(), plan, control)
}

pub fn select_pin(
    options: &CaptureOptions,
    verify: impl FnOnce(&Path) -> Result<std::fs::File, String>,
) -> Result<Plan, String> {
    let writer = Writer::select(options, Transport::Direct, "h264_nvenc", 60, verify)?;
    Ok(direct_plan(writer, vec!["h264_nvenc"], 60, None))
}
