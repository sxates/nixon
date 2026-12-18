//! Shared word-error-rate plumbing for the transcription evals: `transcription_wer.rs`
//! (agreement with Zoom's captions, specs/0067) and `asr_bakeoff.rs` (human-checked
//! references, specs/0094).

#![allow(dead_code)] // each harness uses a different part of this module

use std::path::{Path, PathBuf};

pub const SAMPLE_RATE: usize = 16_000;

/// Audio handed to an in-process engine in one call, in seconds.
///
/// **Not cosmetic.** The first run of the WER harness fed each engine one 5-minute buffer
/// and reported Whisper at ~100% WER, which is not a model failing: it is a harness feeding
/// an engine something the app never feeds it. Nixon transcribes *VAD segments*: the live
/// path sends a few seconds at a time and import segments the file first. Whisper's params
/// set `no_timestamps(true)` precisely because the app owns the segmentation, so a long
/// blob loses most of its content. In-process engines get the same 30-second windows, the
/// closest fair analogue of production.
pub const CHUNK_SECS: usize = 30;

// ---------------------------------------------------------------------------
// Corpus + models discovery
// ---------------------------------------------------------------------------

/// The eval corpus: `NIXON_DIARIZATION_EVAL_DIR`, else `zoom-samples/` beside the repo.
pub fn eval_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("NIXON_DIARIZATION_EVAL_DIR") {
        let p = PathBuf::from(dir);
        return p.is_dir().then_some(p);
    }
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    [
        repo_root.join("..").join("zoom-samples"),
        repo_root.join("..").join("..").join("zoom-samples"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
}

pub fn models_root() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("NIXON_TEST_MODELS_DIR") {
        return Some(PathBuf::from(dir));
    }
    let data = dirs::data_dir()?;
    ["ai.vinyl.app", "ai.vinyl.app.debug"]
        .iter()
        .map(|id| data.join(id).join("models"))
        .find(|p| p.is_dir())
}

/// Installed Whisper models' catalogue names (filename minus `ggml-` and `.bin`), largest
/// file first.
pub fn installed_whisper_models(root: &Path) -> Vec<String> {
    let mut found: Vec<(u64, String)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            (name.starts_with("ggml-") && name.ends_with(".bin"))
                .then(|| (e.metadata().ok().map(|m| m.len()).unwrap_or(0), name))
        })
        .collect();
    found.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    found
        .into_iter()
        .map(|(_, name)| {
            name.trim_start_matches("ggml-")
                .trim_end_matches(".bin")
                .to_string()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// WER
// ---------------------------------------------------------------------------

/// Lowercase, strip everything but letters/digits/apostrophes, collapse whitespace.
/// Both sides get the same treatment, so punctuation and casing (which the engines
/// format differently and which nobody reads a transcript for) cannot skew the result.
pub fn normalize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Levenshtein over words → (WER, substitutions+deletions+insertions, reference length).
pub fn wer(reference: &[String], hypothesis: &[String]) -> (f64, usize, usize) {
    let n = reference.len();
    let m = hypothesis.len();
    if n == 0 {
        return (f64::NAN, 0, 0);
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = usize::from(reference[i - 1] != hypothesis[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let dist = prev[m];
    (dist as f64 / n as f64, dist, n)
}

/// One reference line's share of an alignment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineScore {
    /// Substitutions + deletions of this line's words, plus insertions placed after them.
    pub errors: usize,
    pub ref_words: usize,
    /// The hypothesis words aligned to this line (for the reference QA listing).
    pub hyp: Vec<String>,
}

/// Align `hyp` against the concatenation of `ref_lines` (minimum edit distance, the same
/// cost as [`wer`]) and split the edits by reference line. An insertion belongs to the
/// line of the last reference word before it (the first line when nothing precedes it).
/// The sum of `errors` equals the [`wer`] distance of the joined reference.
pub fn score_lines(ref_lines: &[Vec<String>], hyp: &[String]) -> Vec<LineScore> {
    let reference: Vec<&String> = ref_lines.iter().flatten().collect();
    let line_of: Vec<usize> = ref_lines
        .iter()
        .enumerate()
        .flat_map(|(i, words)| std::iter::repeat_n(i, words.len()))
        .collect();
    let (n, m) = (reference.len(), hyp.len());
    let mut out: Vec<LineScore> = ref_lines
        .iter()
        .map(|words| LineScore {
            ref_words: words.len(),
            ..LineScore::default()
        })
        .collect();
    if out.is_empty() {
        return out;
    }

    // Full DP table for the backtrace. 10-minute clips are ~1-2k words a side: a few MB.
    let w = m + 1;
    let mut d = vec![0u32; (n + 1) * w];
    for (j, cell) in d.iter_mut().take(w).enumerate() {
        *cell = j as u32;
    }
    for i in 1..=n {
        d[i * w] = i as u32;
        for j in 1..=m {
            let cost = u32::from(*reference[i - 1] != hyp[j - 1]);
            d[i * w + j] = (d[(i - 1) * w + j] + 1)
                .min(d[i * w + j - 1] + 1)
                .min(d[(i - 1) * w + j - 1] + cost);
        }
    }

    // Walk back from the end, collecting (line, error?, hyp word?) per step.
    let (mut i, mut j) = (n, m);
    let mut steps: Vec<(Option<usize>, bool, Option<usize>)> = Vec::new(); // (ref idx, err, hyp idx)
    while i > 0 || j > 0 {
        let here = d[i * w + j];
        if i > 0 && j > 0 {
            let cost = u32::from(*reference[i - 1] != hyp[j - 1]);
            if here == d[(i - 1) * w + j - 1] + cost {
                steps.push((Some(i - 1), cost == 1, Some(j - 1)));
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && here == d[(i - 1) * w + j] + 1 {
            steps.push((Some(i - 1), true, None)); // deletion
            i -= 1;
        } else {
            steps.push((None, true, Some(j - 1))); // insertion
            j -= 1;
        }
    }
    steps.reverse();

    let mut current_line = 0usize;
    for (ref_idx, err, hyp_idx) in steps {
        if let Some(r) = ref_idx {
            current_line = line_of[r];
        }
        let line = &mut out[current_line];
        line.errors += usize::from(err);
        if let Some(h) = hyp_idx {
            line.hyp.push(hyp[h].clone());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Bootstrap confidence intervals (resampling reference lines)
// ---------------------------------------------------------------------------

/// Deterministic xorshift64*, so a re-run prints the same interval.
struct Rng(u64);

impl Rng {
    fn next_index(&mut self, len: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % len as u64) as usize
    }
}

pub const BOOTSTRAP_ITERS: usize = 2_000;

fn percentile_interval(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| values[((values.len() - 1) as f64 * q).round() as usize];
    (at(0.025), at(0.975))
}

/// 95% bootstrap interval of the pooled WER over `(errors, ref_words)` lines.
pub fn bootstrap_wer(lines: &[(usize, usize)]) -> (f64, f64) {
    if lines.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut values = Vec::with_capacity(BOOTSTRAP_ITERS);
    for _ in 0..BOOTSTRAP_ITERS {
        let (mut e, mut r) = (0usize, 0usize);
        for _ in 0..lines.len() {
            let (le, lr) = lines[rng.next_index(lines.len())];
            e += le;
            r += lr;
        }
        values.push(if r == 0 { 0.0 } else { e as f64 / r as f64 });
    }
    percentile_interval(values)
}

/// 95% paired-bootstrap interval of WER(a) - WER(b) over the same reference lines.
/// An interval that contains 0 means the data can't tell the two engines apart.
pub fn bootstrap_diff(a: &[(usize, usize)], b: &[(usize, usize)]) -> (f64, f64) {
    assert_eq!(a.len(), b.len(), "paired bootstrap needs the same lines");
    if a.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut values = Vec::with_capacity(BOOTSTRAP_ITERS);
    for _ in 0..BOOTSTRAP_ITERS {
        let (mut ea, mut eb, mut r) = (0usize, 0usize, 0usize);
        for _ in 0..a.len() {
            let k = rng.next_index(a.len());
            ea += a[k].0;
            eb += b[k].0;
            r += a[k].1;
        }
        values.push(if r == 0 {
            0.0
        } else {
            (ea as f64 - eb as f64) / r as f64
        });
    }
    percentile_interval(values)
}

// ---------------------------------------------------------------------------
// Audio out
// ---------------------------------------------------------------------------

/// Write 16 kHz mono f32 samples as a 16-bit PCM WAV (what external engines read).
pub fn write_wav_16k_mono(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&(SAMPLE_RATE as u32).to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE as u32 * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        normalize(s)
    }

    #[test]
    fn line_scores_sum_to_the_plain_wer_distance() {
        let lines = vec![
            words("the quick brown fox"),
            words("jumps over the lazy dog"),
        ];
        let hyp = words("the quick brown box jumps over lazy dog today");
        let scored = score_lines(&lines, &hyp);
        let joined: Vec<String> = lines.iter().flatten().cloned().collect();
        let (_, dist, _) = wer(&joined, &hyp);
        assert_eq!(scored.iter().map(|l| l.errors).sum::<usize>(), dist);
        assert_eq!(scored[0].errors, 1, "fox→box");
        assert_eq!(scored[1].errors, 2, "missing 'the' + inserted 'today'");
        assert_eq!(scored[1].hyp, words("jumps over lazy dog today"));
    }

    #[test]
    fn insertion_before_any_reference_word_lands_on_line_one() {
        let scored = score_lines(&[words("hello there")], &words("um hello there"));
        assert_eq!(scored[0].errors, 1);
    }

    #[test]
    fn bootstrap_interval_brackets_the_point_estimate() {
        let lines: Vec<(usize, usize)> = (0..200).map(|i| (i % 5, 10)).collect();
        let point = lines.iter().map(|l| l.0).sum::<usize>() as f64
            / lines.iter().map(|l| l.1).sum::<usize>() as f64;
        let (lo, hi) = bootstrap_wer(&lines);
        assert!(lo < point && point < hi, "{lo} < {point} < {hi}");
        let (dlo, dhi) = bootstrap_diff(&lines, &lines);
        assert_eq!((dlo, dhi), (0.0, 0.0));
    }
}
