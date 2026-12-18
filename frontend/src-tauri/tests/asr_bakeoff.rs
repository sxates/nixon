//! specs/0094: speech-to-text bake-off against human-checked transcripts.
//!
//! `transcription_wer.rs` scores engines against Zoom's captions, which are machine output
//! too. This harness scores them against references a person corrected while listening, so
//! its numbers are accuracy, not agreement.
//!
//! **Reference layout** (inside the eval corpus, never in the repo):
//!   `<corpus>/<sample>/reference/clip-*.{m4a,wav,mp4,mp3}`  the audio window
//!   `<corpus>/<sample>/reference/reference.txt`             one `[mm:ss.s] text` per line
//! Lines starting with `#` are ignored. A file whose header still has a `# DRAFT` line has
//! not been corrected yet and is refused, so an unchecked draft can't produce numbers.
//! (`NIXON_BAKEOFF_ALLOW_DRAFT=1` scores drafts anyway, labelled, for harness work only.)
//!
//! **Engines.** In-process: Parakeet (the app default model) and each Whisper model in
//! `NIXON_BAKEOFF_WHISPER_MODELS` (comma list; default `large-v3-turbo,medium-q5_0`, the
//! installed ones), fed 30-second windows as the app does. External engines (anything the
//! app can't run yet) come from `NIXON_WER_EXTERNAL`: `name=command` pairs separated by
//! `;`. The command gets the clip as a 16 kHz mono 16-bit WAV, via a `{wav}` placeholder or
//! as its last argument, and prints the transcript on stdout. It runs under
//! `/usr/bin/time -l` for its peak memory.
//!
//! **Output.** Per clip and pooled: WER with a 95% bootstrap interval (resampling reference
//! lines), the paired difference from the first engine with its interval, speed (xRT) and
//! peak memory for external engines. Then the reference QA list: lines that every engine
//! gets badly wrong, which usually means the reference is wrong; re-listen to those
//! before quoting numbers. The report is also written to `<corpus>/bakeoff-results/`.
//!
//! Run:
//!   cargo test --features metal --test asr_bakeoff -- --ignored --nocapture

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use app_lib::audio::decoder::decode_audio_file;
use app_lib::parakeet_engine::ParakeetEngine;
use app_lib::whisper_engine::WhisperEngine;

mod eval_wer;

use eval_wer::{
    bootstrap_diff, bootstrap_wer, eval_dir, installed_whisper_models, models_root, normalize,
    score_lines, write_wav_16k_mono, LineScore, CHUNK_SECS, SAMPLE_RATE,
};

/// A line is listed for reference QA when every engine gets at least this share of its
/// words wrong.
const QA_LINE_ERROR_RATE: f64 = 0.3;
/// Lines shorter than this are too noisy to list.
const QA_MIN_WORDS: usize = 3;

// ---------------------------------------------------------------------------
// References
// ---------------------------------------------------------------------------

struct RefLine {
    stamp: String,
    text: String,
    words: Vec<String>,
}

struct RefSample {
    name: String,
    clip: PathBuf,
    lines: Vec<RefLine>,
    draft: bool,
}

/// Parse `reference.txt`: skip `#` lines and blanks, split off a leading `[stamp]`.
fn parse_reference(content: &str) -> (Vec<RefLine>, bool) {
    let mut draft = false;
    let mut lines = Vec::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.starts_with('#') {
            draft |= line
                .trim_start_matches('#')
                .trim_start()
                .starts_with("DRAFT");
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let (stamp, text) = match line.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((stamp, text)) => (stamp.trim().to_string(), text.trim().to_string()),
            None => (String::new(), line.to_string()),
        };
        let words = normalize(&text);
        lines.push(RefLine { stamp, text, words });
    }
    (lines, draft)
}

fn reference_samples(dir: &Path) -> Vec<RefSample> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let ref_dir = entry.path().join("reference");
        let Ok(content) = std::fs::read_to_string(ref_dir.join("reference.txt")) else {
            continue;
        };
        let clip = std::fs::read_dir(&ref_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("clip"))
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| ["m4a", "wav", "mp4", "mp3"].contains(&e))
            });
        let Some(clip) = clip else {
            eprintln!(
                "  {}: reference.txt but no clip-* audio, skipped",
                ref_dir.display()
            );
            continue;
        };
        let (lines, draft) = parse_reference(&content);
        found.push(RefSample {
            name: entry.file_name().to_string_lossy().to_string(),
            clip,
            lines,
            draft,
        });
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

// ---------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------

enum Engine {
    Parakeet,
    Whisper(String),
    External { name: String, cmd: String },
}

impl Engine {
    fn label(&self) -> String {
        match self {
            Engine::Parakeet => "parakeet".to_string(),
            Engine::Whisper(model) => format!("whisper {model}"),
            Engine::External { name, .. } => name.clone(),
        }
    }
}

/// `name=command;name2=command2`.
fn parse_external(spec: &str) -> Vec<(String, String)> {
    spec.split(';')
        .filter_map(|pair| {
            let (name, cmd) = pair.split_once('=')?;
            let (name, cmd) = (name.trim(), cmd.trim());
            (!name.is_empty() && !cmd.is_empty()).then(|| (name.to_string(), cmd.to_string()))
        })
        .collect()
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// Run an external engine on `wav` → (transcript, peak RSS bytes if reported).
fn run_external(cmd: &str, wav: &Path) -> Result<(String, Option<u64>), String> {
    let full = if cmd.contains("{wav}") {
        cmd.replace("{wav}", &shell_quote(wav))
    } else {
        format!("{cmd} {}", shell_quote(wav))
    };
    let out = Command::new("/usr/bin/time")
        .args(["-l", "sh", "-c", &full])
        .output()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let tail: Vec<&str> = stderr.lines().rev().take(8).collect();
        return Err(format!(
            "exit {:?}: {}",
            out.status.code(),
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        ));
    }
    // macOS `time -l` prints e.g. "  123456789  maximum resident set size" (bytes).
    let rss = stderr
        .lines()
        .find(|l| l.contains("maximum resident set size"))
        .and_then(|l| l.split_whitespace().next()?.parse().ok());
    Ok((String::from_utf8_lossy(&out.stdout).into_owned(), rss))
}

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

struct ClipRun {
    lines: Vec<LineScore>,
    secs: f64,
    rss: Option<u64>,
}

fn pairs(lines: &[LineScore]) -> Vec<(usize, usize)> {
    lines.iter().map(|l| (l.errors, l.ref_words)).collect()
}

fn pooled(p: &[(usize, usize)]) -> f64 {
    let (e, r) = p.iter().fold((0, 0), |(e, r), (le, lr)| (e + le, r + lr));
    if r == 0 {
        f64::NAN
    } else {
        e as f64 / r as f64
    }
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn interval((lo, hi): (f64, f64)) -> String {
    format!("[{:.1}, {:.1}]", lo * 100.0, hi * 100.0)
}

fn signed_interval((lo, hi): (f64, f64)) -> String {
    format!("[{:+.1}, {:+.1}]", lo * 100.0, hi * 100.0)
}

/// Peak RSS of the external command's process tree. Under ~50 MB usually means the
/// engine runs in a system service (Apple's SpeechAnalyzer), which this can't see.
fn format_rss(bytes: u64) -> String {
    if bytes < 50_000_000 {
        format!("{} MB (service)", bytes / 1_000_000)
    } else if bytes < 1_000_000_000 {
        format!("{} MB", bytes / 1_000_000)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

#[allow(clippy::too_many_arguments)]
fn row(
    report: &mut String,
    label: &str,
    p: &[(usize, usize)],
    base: &[(usize, usize)],
    is_base: bool,
    audio_secs: f64,
    secs: f64,
    rss: Option<u64>,
) {
    let diff = if is_base {
        "(baseline)".to_string()
    } else {
        format!(
            "{:+.1} {}",
            (pooled(p) - pooled(base)) * 100.0,
            signed_interval(bootstrap_diff(p, base))
        )
    };
    let xrt = if secs > 0.0 {
        format!("{:.1}x", audio_secs / secs)
    } else {
        "-".to_string()
    };
    let mem = rss.map_or("-".to_string(), format_rss);
    let _ = writeln!(
        report,
        "| {label} | {} | {} | {diff} | {xrt} | {mem} |",
        pct(pooled(p)),
        interval(bootstrap_wer(p)),
    );
}

const TABLE_HEAD: &str = "| engine | WER | 95% CI | vs baseline (pp, 95% CI) | xRT | peak RSS |\n|---|---|---|---|---|---|";

#[tokio::test]
#[ignore = "eval harness: needs corrected references in the corpus and the engines' models"]
async fn asr_bakeoff_against_human_references() {
    let Some(dir) = eval_dir() else {
        eprintln!(
            "SKIP: no corpus. Set NIXON_DIARIZATION_EVAL_DIR or put zoom-samples/ beside the repo."
        );
        return;
    };
    let allow_draft = std::env::var("NIXON_BAKEOFF_ALLOW_DRAFT").is_ok();
    let mut samples = reference_samples(&dir);
    for s in samples.iter().filter(|s| s.draft) {
        eprintln!(
            "  {}: reference is still a DRAFT ({})",
            s.name,
            if allow_draft {
                "scored anyway: NIXON_BAKEOFF_ALLOW_DRAFT"
            } else {
                "skipped; delete its `# DRAFT` line once corrected"
            }
        );
    }
    let any_draft = allow_draft && samples.iter().any(|s| s.draft);
    samples.retain(|s| allow_draft || !s.draft);
    if samples.is_empty() {
        eprintln!(
            "SKIP: no corrected references under {}/*/reference/.",
            dir.display()
        );
        return;
    }

    // Decode every clip once.
    let mut audio: Vec<Vec<f32>> = Vec::new();
    for s in &samples {
        let decoded = decode_audio_file(&s.clip)
            .unwrap_or_else(|e| panic!("{}: decode failed: {e}", s.clip.display()));
        audio.push(decoded.to_whisper_format());
    }
    let wav_dir = tempfile::tempdir().expect("tempdir");
    let wavs: Vec<PathBuf> = samples
        .iter()
        .zip(&audio)
        .enumerate()
        .map(|(i, (_, a))| {
            let p = wav_dir.path().join(format!("clip-{i}.wav"));
            write_wav_16k_mono(&p, a).expect("write wav");
            p
        })
        .collect();

    // Engines.
    let root = models_root();
    let mut engines: Vec<Engine> = Vec::new();
    let parakeet = match &root {
        Some(root) => {
            let engine =
                ParakeetEngine::new_with_models_dir(Some(root.clone())).expect("parakeet engine");
            engine.discover_models().await.ok();
            let ok = engine
                .load_model(app_lib::config::DEFAULT_PARAKEET_MODEL)
                .await
                .is_ok();
            ok.then_some(engine)
        }
        None => None,
    };
    let whisper = root.as_ref().map(|root| {
        WhisperEngine::new_with_models_dir(Some(root.clone())).expect("whisper engine")
    });
    if let (Some(root), Some(whisper)) = (&root, &whisper) {
        whisper.discover_models().await.ok();
        let installed = installed_whisper_models(root);
        let wanted = std::env::var("NIXON_BAKEOFF_WHISPER_MODELS")
            .unwrap_or_else(|_| "large-v3-turbo,medium-q5_0".to_string());
        for model in wanted.split(',').map(str::trim).filter(|m| !m.is_empty()) {
            if installed.iter().any(|m| m == model) {
                engines.push(Engine::Whisper(model.to_string()));
            } else {
                eprintln!("NOTE: whisper {model} not installed, skipped");
            }
        }
    }
    // The first engine is the baseline every other one is compared with: the first Whisper
    // model listed (large-v3-turbo by default, the strongest engine Nixon ships today).
    if parakeet.is_some() {
        engines.push(Engine::Parakeet);
    } else {
        eprintln!("NOTE: parakeet model not loadable, skipped");
    }
    for (name, cmd) in parse_external(&std::env::var("NIXON_WER_EXTERNAL").unwrap_or_default()) {
        engines.push(Engine::External { name, cmd });
    }
    assert!(!engines.is_empty(), "no engines to score");

    // Run: engine-major, so each Whisper model loads once.
    let mut runs: Vec<Vec<Option<ClipRun>>> = Vec::new();
    for engine in &engines {
        eprintln!("running {} ...", engine.label());
        if let (Engine::Whisper(model), Some(whisper)) = (engine, &whisper) {
            whisper
                .load_model(model)
                .await
                .unwrap_or_else(|e| panic!("load whisper {model}: {e}"));
        }
        let mut per_clip = Vec::new();
        for (i, sample) in samples.iter().enumerate() {
            let started = Instant::now();
            let mut rss = None;
            let text = match engine {
                Engine::Parakeet | Engine::Whisper(_) => {
                    let mut parts = Vec::new();
                    for chunk in audio[i].chunks(CHUNK_SECS * SAMPLE_RATE) {
                        let result = match engine {
                            Engine::Parakeet => {
                                parakeet
                                    .as_ref()
                                    .unwrap()
                                    .transcribe_audio(chunk.to_vec())
                                    .await
                            }
                            _ => {
                                whisper
                                    .as_ref()
                                    .unwrap()
                                    .transcribe_audio(chunk.to_vec(), Some("en".to_string()))
                                    .await
                            }
                        };
                        match result {
                            Ok(t) => parts.push(t),
                            Err(e) => eprintln!("    [{}] chunk FAILED: {e}", engine.label()),
                        }
                    }
                    Some(parts.join(" "))
                }
                Engine::External { cmd, .. } => match run_external(cmd, &wavs[i]) {
                    Ok((text, peak)) => {
                        rss = peak;
                        Some(text)
                    }
                    Err(e) => {
                        eprintln!("    [{}] {}: FAILED {e}", engine.label(), sample.name);
                        None
                    }
                },
            };
            let secs = started.elapsed().as_secs_f64();
            per_clip.push(text.map(|text| {
                let ref_lines: Vec<Vec<String>> =
                    sample.lines.iter().map(|l| l.words.clone()).collect();
                ClipRun {
                    lines: score_lines(&ref_lines, &normalize(&text)),
                    secs,
                    rss,
                }
            }));
        }
        runs.push(per_clip);
    }

    // Report.
    let mut report = String::new();
    let _ = writeln!(
        report,
        "# ASR bake-off — {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    );
    if any_draft {
        let _ = writeln!(
            report,
            "**DRAFT REFERENCES INCLUDED: these numbers are not quotable.**\n"
        );
    }
    let _ = writeln!(
        report,
        "Reference: human-corrected transcripts (specs/0094). WER over normalized words; \
         95% intervals by bootstrap over reference lines ({} resamples). \"vs baseline\" is the \
         paired difference from the first engine: an interval containing 0 means no detectable \
         difference. Peak RSS is measured for external engines only.\n",
        eval_wer::BOOTSTRAP_ITERS
    );
    let base = 0usize;
    let mut pooled_pairs: Vec<Vec<(usize, usize)>> = vec![Vec::new(); engines.len()];
    let mut pooled_secs = vec![0f64; engines.len()];
    let mut pooled_rss: Vec<Option<u64>> = vec![None; engines.len()];
    let mut complete = vec![true; engines.len()];
    let mut total_audio = 0f64;
    for (i, sample) in samples.iter().enumerate() {
        let audio_secs = audio[i].len() as f64 / SAMPLE_RATE as f64;
        total_audio += audio_secs;
        let words: usize = sample.lines.iter().map(|l| l.words.len()).sum();
        let _ = writeln!(
            report,
            "## {} ({:.0} s, {} reference words{})\n\n{TABLE_HEAD}",
            sample.name,
            audio_secs,
            words,
            if sample.draft { ", DRAFT" } else { "" }
        );
        let base_pairs = runs[base][i].as_ref().map(|r| pairs(&r.lines));
        for (e, engine) in engines.iter().enumerate() {
            let Some(run) = &runs[e][i] else {
                complete[e] = false;
                let _ = writeln!(report, "| {} | failed | | | | |", engine.label());
                continue;
            };
            let p = pairs(&run.lines);
            pooled_pairs[e].extend(&p);
            pooled_secs[e] += run.secs;
            pooled_rss[e] = pooled_rss[e].max(run.rss);
            let base_p = base_pairs.clone().unwrap_or_else(|| p.clone());
            row(
                &mut report,
                &engine.label(),
                &p,
                &base_p,
                e == base || base_pairs.is_none(),
                audio_secs,
                run.secs,
                run.rss,
            );
        }
        report.push('\n');
    }
    if samples.len() > 1 {
        let _ = writeln!(report, "## Pooled ({:.0} s)\n\n{TABLE_HEAD}", total_audio);
        for (e, engine) in engines.iter().enumerate() {
            if !complete[e] || !complete[base] {
                let _ = writeln!(
                    report,
                    "| {} | incomplete (a clip failed) | | | | |",
                    engine.label()
                );
                continue;
            }
            row(
                &mut report,
                &engine.label(),
                &pooled_pairs[e],
                &pooled_pairs[base],
                e == base,
                total_audio,
                pooled_secs[e],
                pooled_rss[e],
            );
        }
        report.push('\n');
    }

    // Reference QA: lines every engine gets badly wrong.
    let _ = writeln!(
        report,
        "## Reference QA\n\nLines where every engine gets at least {:.0}% of the words wrong. \
         Usually the reference is wrong: re-listen before quoting numbers.\n",
        QA_LINE_ERROR_RATE * 100.0
    );
    let mut flagged = 0;
    for (i, sample) in samples.iter().enumerate() {
        for (l, line) in sample.lines.iter().enumerate() {
            if line.words.len() < QA_MIN_WORDS {
                continue;
            }
            let all_bad = runs.iter().all(|r| {
                r[i].as_ref().is_some_and(|run| {
                    run.lines[l].errors as f64 / line.words.len() as f64 >= QA_LINE_ERROR_RATE
                })
            });
            if !all_bad {
                continue;
            }
            flagged += 1;
            let _ = writeln!(
                report,
                "- **{} [{}]** {}",
                sample.name, line.stamp, line.text
            );
            for (e, engine) in engines.iter().enumerate() {
                if let Some(run) = &runs[e][i] {
                    let _ = writeln!(
                        report,
                        "  - {}: {}",
                        engine.label(),
                        run.lines[l].hyp.join(" ")
                    );
                }
            }
        }
    }
    if flagged == 0 {
        let _ = writeln!(report, "_None._");
    }

    println!("\n{report}");
    let out_dir = dir.join("bakeoff-results");
    if std::fs::create_dir_all(&out_dir).is_ok() {
        let path = out_dir.join(format!(
            "{}.md",
            chrono::Local::now().format("%Y-%m-%d-%H%M")
        ));
        if std::fs::write(&path, &report).is_ok() {
            eprintln!("report written to {}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_parsing_drops_comments_and_stamps_and_spots_drafts() {
        let (lines, draft) = parse_reference(
            "# Reference\n# DRAFT: pre-filled\n\n[00:00.9] Oh, yeah. Let me record.\nno stamp here\n",
        );
        assert!(draft);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].stamp, "00:00.9");
        assert_eq!(lines[0].words, normalize("oh yeah let me record"));
        assert_eq!(lines[1].stamp, "");
        let (_, draft) = parse_reference("# Reference\n[00:01.0] corrected\n");
        assert!(!draft);
    }

    #[test]
    fn external_spec_parses_pairs_and_ignores_junk() {
        let parsed = parse_external("apple=/x/speech {wav}; qwen = sherpa --a=b ;;broken");
        assert_eq!(
            parsed,
            vec![
                ("apple".to_string(), "/x/speech {wav}".to_string()),
                ("qwen".to_string(), "sherpa --a=b".to_string()),
            ]
        );
    }

    #[test]
    fn rss_formatting_flags_out_of_process_engines() {
        assert_eq!(format_rss(12_000_000), "12 MB (service)");
        assert_eq!(format_rss(450_000_000), "450 MB");
        assert_eq!(format_rss(1_900_000_000), "1.9 GB");
    }

    #[test]
    fn shell_quote_survives_spaces_and_quotes() {
        assert_eq!(
            shell_quote(Path::new("/a b/it's.wav")),
            r"'/a b/it'\''s.wav'"
        );
    }
}
