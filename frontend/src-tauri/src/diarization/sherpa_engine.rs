//! The offline diarizer over the official `sherpa-onnx` crate (specs/0093).
//!
//! Replaces our own unsafe `sherpa-rs-sys` binding (specs/0053 W2), which existed only
//! because `sherpa-rs` hardcoded `num_threads: 1`. The official crate exposes
//! `num_threads` on both model configs, returns `None` for a null result, and takes a
//! borrowed `FnMut` progress callback, so this module needs no `unsafe` of its own.
//!
//! What it still adds over the crate:
//! - model-file existence checks with clear errors;
//! - the "no segments" error text `crate::diarization::sherpa` matches on
//!   (`NO_SEGMENTS_MARKER`) to tell "no speech" apart from a real failure;
//! - specs/0084 W1: a null result is an error (never "no speech"), and a panicking
//!   progress closure is caught here, because the crate aborts the process when a
//!   callback panics across its C frame.

use std::path::Path;

use anyhow::{anyhow, Result};
use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerDiarizationSegment, OfflineSpeakerSegmentationModelConfig,
    OfflineSpeakerSegmentationPyannoteModelConfig, SpeakerEmbeddingExtractorConfig,
};

/// One diarized turn.
#[derive(Debug, Clone)]
pub struct Segment {
    pub start: f32,
    pub end: f32,
    pub speaker: i32,
}

/// Construction knobs: clustering, the duration filters, the ONNX provider and the
/// thread count for both models.
#[derive(Debug, Clone)]
pub struct ThreadedDiarizeConfig {
    pub num_clusters: i32,
    pub threshold: f32,
    pub min_duration_on: f32,
    pub min_duration_off: f32,
    pub provider: String,
    pub num_threads: i32,
}

impl ThreadedDiarizeConfig {
    /// Build with `num_threads` from [`crate::diarization::accel::diarizer_threads`].
    pub fn with_defaults(
        num_clusters: i32,
        threshold: f32,
        min_duration_on: f32,
        min_duration_off: f32,
        provider: String,
    ) -> Self {
        Self {
            num_clusters,
            threshold,
            min_duration_on,
            min_duration_off,
            provider,
            num_threads: crate::diarization::accel::diarizer_threads() as i32,
        }
    }

    /// [`Self::with_defaults`], with one thread in safe mode (specs/0084 W1).
    pub fn for_mode(
        num_clusters: i32,
        threshold: f32,
        min_duration_on: f32,
        min_duration_off: f32,
        provider: String,
        safe: bool,
    ) -> Self {
        Self {
            num_threads: crate::diarization::accel::diarizer_threads_for(safe) as i32,
            ..Self::with_defaults(
                num_clusters,
                threshold,
                min_duration_on,
                min_duration_off,
                provider,
            )
        }
    }

    fn to_sherpa(
        &self,
        segmentation_model: &Path,
        embedding_model: &Path,
    ) -> OfflineSpeakerDiarizationConfig {
        let path = |p: &Path| Some(p.to_string_lossy().into_owned());
        OfflineSpeakerDiarizationConfig {
            segmentation: OfflineSpeakerSegmentationModelConfig {
                pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                    model: path(segmentation_model),
                    // The crate's default (0.1), which is also what 1.12.9 hardcoded.
                    ..Default::default()
                },
                num_threads: self.num_threads,
                debug: false,
                provider: Some(self.provider.clone()),
            },
            embedding: SpeakerEmbeddingExtractorConfig {
                model: path(embedding_model),
                num_threads: self.num_threads,
                debug: false,
                provider: Some(self.provider.clone()),
            },
            clustering: FastClusteringConfig {
                num_clusters: self.num_clusters,
                threshold: self.threshold,
                compute_confidence: false,
            },
            min_duration_on: self.min_duration_on,
            min_duration_off: self.min_duration_off,
        }
    }
}

/// Owns the sherpa diarizer.
pub struct ThreadedDiarize {
    sd: OfflineSpeakerDiarization,
}

impl std::fmt::Debug for ThreadedDiarize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadedDiarize").finish_non_exhaustive()
    }
}

impl ThreadedDiarize {
    pub fn new(
        segmentation_model: &Path,
        embedding_model: &Path,
        config: ThreadedDiarizeConfig,
    ) -> Result<Self> {
        for (what, path) in [
            ("segmentation", segmentation_model),
            ("embedding", embedding_model),
        ] {
            if !path.exists() {
                return Err(anyhow!("{what} model not found: {}", path.display()));
            }
            // The crate passes paths through `CString::new(..).unwrap()`.
            if path.as_os_str().as_encoded_bytes().contains(&0) {
                return Err(anyhow!("{what} model path contains a NUL byte"));
            }
        }
        if config.provider.contains('\0') {
            return Err(anyhow!("provider string contains a NUL byte"));
        }

        let sd = OfflineSpeakerDiarization::create(
            &config.to_sherpa(segmentation_model, embedding_model),
        )
        .ok_or_else(|| anyhow!("Failed to initialize offline speaker diarization"))?;

        log::info!(
            "diarization: sherpa-onnx {} diarizer initialized on '{}' with {} ONNX thread(s)",
            sherpa_onnx::version(),
            config.provider,
            config.num_threads
        );
        Ok(Self { sd })
    }

    /// Run diarization over 16 kHz mono f32 samples.
    ///
    /// `on_progress(processed_chunks, total_chunks)` is called synchronously on this
    /// thread as embeddings are computed. The engine always runs to completion.
    ///
    /// The empty-result error text ("No segments found or invalid pointer.") is the
    /// one `crate::diarization::sherpa` matches as `NO_SEGMENTS_MARKER`.
    pub fn compute(
        &mut self,
        samples: &[f32],
        on_progress: Option<&mut dyn FnMut(i32, i32)>,
    ) -> Result<Vec<Segment>> {
        let result = match on_progress {
            Some(cb) => self
                .sd
                .process_with_callback(samples, |done, total| guarded_progress(cb, done, total)),
            None => self.sd.process(samples),
        };
        collect_segments(result.map(|r| r.sort_by_start_time()))
    }
}

/// specs/0084 W1: `None` (sherpa's internal failure) is an error whose text avoids
/// `NO_SEGMENTS_MARKER`, so a broken engine never reads as "no speech".
fn collect_segments(
    sorted: Option<Vec<OfflineSpeakerDiarizationSegment>>,
) -> Result<Vec<Segment>> {
    let Some(sorted) = sorted else {
        return Err(anyhow!(
            "The speaker identification engine returned no result (internal failure)"
        ));
    };
    if sorted.is_empty() {
        return Err(anyhow!("No segments found or invalid pointer."));
    }
    Ok(sorted
        .into_iter()
        .map(|s| Segment {
            start: s.start,
            end: s.end,
            speaker: s.speaker,
        })
        .collect())
}

/// specs/0084 W1: a panic can't unwind across sherpa's C frame (the crate aborts the
/// process). The closure emits events and takes the run-registry lock, so guard it: a
/// panic here costs progress reporting, never the app.
fn guarded_progress(cb: &mut dyn FnMut(i32, i32), done: i32, total: i32) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(done, total))).is_err() {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::warn!("diarization: the progress callback panicked; progress is lost");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If this ever reads 1, long meetings crawl on one core again (specs/0053 W2).
    #[test]
    fn config_carries_more_than_one_thread_by_default() {
        let config = ThreadedDiarizeConfig::with_defaults(0, 0.8, 0.3, 0.5, "cpu".to_string());
        assert!(
            config.num_threads > 1
                || std::thread::available_parallelism()
                    .map(|p| p.get())
                    .unwrap_or(1)
                    == 1,
            "diarizer must not be pinned to one thread; got {}",
            config.num_threads
        );
        let sherpa = config.to_sherpa(Path::new("/s.onnx"), Path::new("/e.onnx"));
        assert_eq!(sherpa.segmentation.num_threads, config.num_threads);
        assert_eq!(sherpa.embedding.num_threads, config.num_threads);
        assert_eq!(sherpa.segmentation.pyannote.window_shift_ratio, 0.1);
    }

    /// specs/0084 W1: a null result from sherpa is an error, never "no speech".
    #[test]
    fn a_null_result_is_an_error_not_no_speech() {
        let msg = format!("{:#}", collect_segments(None).expect_err("None must error"));
        assert!(msg.contains("no result"), "got: {msg}");
        assert!(
            !msg.contains("No segments found"),
            "a broken engine must not read as \"no speech\": {msg}"
        );
    }

    #[test]
    fn an_empty_result_is_the_no_segments_error() {
        let msg = format!("{:#}", collect_segments(Some(Vec::new())).unwrap_err());
        assert!(msg.contains("No segments found"), "got: {msg}");
    }

    /// specs/0084 W1: a panicking progress closure is contained, and later ticks still
    /// reach a healthy closure.
    #[test]
    fn a_panicking_progress_closure_does_not_escape() {
        let mut boom = |_: i32, _: i32| panic!("progress sink exploded");
        guarded_progress(&mut boom, 1, 10);
        let mut seen = Vec::new();
        let mut ok = |d: i32, t: i32| seen.push((d, t));
        guarded_progress(&mut ok, 2, 3);
        assert_eq!(seen, [(2, 3)]);
    }

    /// specs/0084 W1: safe mode builds the diarizer on one thread.
    #[test]
    fn safe_mode_config_has_one_thread() {
        let config = ThreadedDiarizeConfig::for_mode(0, 0.8, 0.3, 0.5, "cpu".to_string(), true);
        assert_eq!(config.num_threads, 1);
        assert_eq!(config.provider, "cpu");
    }

    /// A missing model file is a clean error, never a crash in the engine.
    #[test]
    fn missing_model_files_error_cleanly() {
        let missing = Path::new("/nonexistent/model.onnx");
        let err = ThreadedDiarize::new(
            missing,
            missing,
            ThreadedDiarizeConfig::with_defaults(0, 0.8, 0.3, 0.5, "cpu".to_string()),
        )
        .expect_err("missing models must error");
        assert!(format!("{err:#}").contains("not found"), "got: {err:#}");
    }
}
