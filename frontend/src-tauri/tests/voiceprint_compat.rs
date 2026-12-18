//! specs/0093: are voiceprints stored by one sherpa-onnx version still comparable with
//! vectors computed by another? Local only (`#[ignore]`): needs the downloaded
//! embedding model and a 16 kHz mono WAV.
//!
//! Run once per engine build, then compare:
//!
//! ```text
//! # on the OLD engine's checkout
//! NIXON_VP_WAV=/path/to/16k-mono.wav NIXON_VP_OUT=/tmp/vp-old.json \
//!   cargo test --features metal --test voiceprint_compat -- --ignored --nocapture
//! # on the NEW engine's checkout
//! NIXON_VP_WAV=/path/to/16k-mono.wav NIXON_VP_OUT=/tmp/vp-new.json \
//!   NIXON_VP_COMPARE=/tmp/vp-old.json \
//!   cargo test --features metal --test voiceprint_compat -- --ignored --nocapture
//! ```
//!
//! The comparison asserts cosine ≥ 0.99 for every slice: below that, voiceprints
//! enrolled on the old engine would need re-enrolment.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use app_lib::audio::decoder::decode_audio_file;
use app_lib::diarization::embedding::ClusterEmbedder;
use app_lib::diarization::SpeakerTurn;

const EMBEDDING_FILE: &str = "nemo_en_titanet_large.onnx";
/// Slices of this many seconds, starting every `STRIDE_SECS`, up to `SLICES` of them.
const SLICE_SECS: f32 = 8.0;
const STRIDE_SECS: f32 = 97.0;
const SLICES: usize = 20;
const MIN_COSINE: f32 = 0.99;

fn embedding_model() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("NIXON_TEST_DIARIZATION_DIR") {
        roots.push(PathBuf::from(dir));
    }
    if let Some(data) = dirs::data_dir() {
        for id in ["ai.vinyl.app", "ai.vinyl.app.debug"] {
            roots.push(data.join(id).join("models").join("diarization"));
        }
    }
    roots
        .into_iter()
        .map(|d| d.join(EMBEDDING_FILE))
        .find(|p| p.exists())
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na * nb)
}

#[test]
#[ignore = "local voiceprint compatibility check; run with --ignored"]
fn voiceprints_match_across_engine_versions() {
    let (Ok(wav), Ok(out)) = (std::env::var("NIXON_VP_WAV"), std::env::var("NIXON_VP_OUT")) else {
        eprintln!("set NIXON_VP_WAV and NIXON_VP_OUT; skipping");
        return;
    };
    let Some(model) = embedding_model() else {
        eprintln!("embedding model not found; skipping");
        return;
    };

    let samples = decode_audio_file(std::path::Path::new(&wav))
        .expect("decode wav")
        .to_whisper_format();
    let total_secs = samples.len() as f32 / 16_000.0;
    // One pseudo-speaker per slice, so each key is one embedding of fixed audio.
    let turns: Vec<SpeakerTurn> = (0..SLICES)
        .map(|i| i as f32 * STRIDE_SECS + 5.0)
        .filter(|start| start + SLICE_SECS <= total_secs)
        .enumerate()
        .map(|(i, start)| SpeakerTurn {
            start,
            end: start + SLICE_SECS,
            speaker: format!("slice_{i:02}"),
        })
        .collect();
    assert!(!turns.is_empty(), "audio too short");

    let mut embedder = ClusterEmbedder::new(&model).expect("embedder");
    let vectors: BTreeMap<String, Vec<f32>> = embedder
        .embeddings_for_turns(&turns, &samples)
        .into_iter()
        .collect();
    assert_eq!(vectors.len(), turns.len(), "every slice should embed");
    std::fs::write(&out, serde_json::to_vec(&vectors).unwrap()).expect("write vectors");
    eprintln!(
        "wrote {} vectors (dim {}) to {out}",
        vectors.len(),
        embedder.dim()
    );

    let Ok(compare) = std::env::var("NIXON_VP_COMPARE") else {
        return;
    };
    // serde_json writes NaN as null: sherpa-onnx 1.12.9 returned all-NaN vectors for some
    // slices (#2844). Those carry nothing to compare, so they are reported and skipped.
    let other: HashMap<String, Vec<Option<f32>>> =
        serde_json::from_slice(&std::fs::read(&compare).expect("read compare")).unwrap();
    let mut worst = f32::MAX;
    for (key, v) in &vectors {
        let o = other
            .get(key)
            .unwrap_or_else(|| panic!("{key} missing in {compare}"));
        let Some(o) = o.iter().copied().collect::<Option<Vec<f32>>>() else {
            eprintln!("{key}: the other run's vector is NaN; skipped");
            continue;
        };
        assert_eq!(o.len(), v.len(), "dimension changed");
        let c = cosine(v, &o);
        eprintln!("{key}: cosine {c:.6}");
        worst = worst.min(c);
    }
    assert!(worst < f32::MAX, "no comparable slices");
    eprintln!("worst cosine {worst:.6}");
    assert!(
        worst >= MIN_COSINE,
        "worst cosine {worst:.4} < {MIN_COSINE}: stored voiceprints would need re-enrolment"
    );
}
