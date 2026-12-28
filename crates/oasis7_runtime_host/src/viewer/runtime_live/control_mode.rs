use super::*;

impl ViewerRuntimeLiveServer {
    pub(super) fn apply_playback_control_in_live_mode(
        &mut self,
        mode: PlaybackControl,
        request_id: Option<u64>,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        match mode {
            PlaybackControl::Pause => {
                self.apply_control_mode(LiveControl::Pause, request_id, session, writer)
            }
            PlaybackControl::Play => {
                self.apply_control_mode(LiveControl::Play, request_id, session, writer)
            }
            PlaybackControl::Step { count } => {
                self.apply_control_mode(LiveControl::Step { count }, request_id, session, writer)
            }
            PlaybackControl::Seek { tick } => {
                self.pause_auto_play(session)?;
                session.next_play_step_at = None;
                session.transient_play_failures = 0;
                emit_stderr_or_event(
                    Level::INFO,
                    format!(
                        "viewer runtime live: ignore seek control in live mode (target_tick={tick})"
                    )
                    .as_str(),
                    "viewer runtime live ignored seek control in live mode",
                );
                Ok(())
            }
        }
    }

    pub(super) fn apply_control_mode(
        &mut self,
        mode: LiveControl,
        request_id: Option<u64>,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if let Err(reason) = self.ensure_gameplay_ready_for_control(&mode) {
            return self.block_gameplay_control(
                session,
                writer,
                control_mode_label(&mode),
                "gameplay control rejected before world advance",
                reason,
                request_id,
                0,
                0,
                false,
            );
        }
        match mode {
            LiveControl::Pause => {
                self.pause_auto_play(session)?;
                session.next_play_step_at = None;
                session.transient_play_failures = 0;
            }
            LiveControl::Play => {
                self.resume_auto_play(session)?;
            }
            LiveControl::Step { count } => {
                self.pause_auto_play(session)?;
                session.next_play_step_at = None;
                session.transient_play_failures = 0;
                self.advance_runtime(session, writer, "step", count.max(1), request_id, true)?;
            }
        }
        if matches!(mode, LiveControl::Play | LiveControl::Pause) {
            self.publish_live_control_state(session, writer, request_id, true)?;
        }
        Ok(())
    }
}
