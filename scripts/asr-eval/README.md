# ASR bake-off tools (specs/0094)

Eval-only. Nothing here ships in the app. Tools and models live in `asr-eval/` beside the
repo (override with `ASR_EVAL_TOOLS`), next to the `zoom-samples/` corpus.

## Setup

```bash
T=../asr-eval   # from the repo root
B=https://github.com/k2-fsa/sherpa-onnx/releases/download
mkdir -p $T/{bin,cohere,qwen3,vad}
curl -L $B/asr-models/silero_vad.onnx -o $T/vad/silero_vad.onnx
curl -L $B/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2 | tar -xj -C $T/qwen3
curl -L $B/asr-models/sherpa-onnx-cohere-transcribe-2.0-nano-int8.tar.bz2 | tar -xj -C $T/cohere
curl -L $B/v2.0.4/sherpa-onnx-v2.0.4-osx-arm64-shared.tar.bz2 | tar -xj -C $T/bin

# Cohere Transcribe 2.0 Nano needs sherpa-onnx newer than v2.0.4 (#4481, #4535; built
# at 0dc98a4 on 2026-12-17). Drop this once a release includes them.
git clone https://github.com/k2-fsa/sherpa-onnx.git $T/src/sherpa-onnx
cmake -S $T/src/sherpa-onnx -B $T/src/sherpa-onnx/build -DCMAKE_BUILD_TYPE=Release \
  -DBUILD_SHARED_LIBS=ON -DSHERPA_ONNX_ENABLE_PYTHON=OFF -DSHERPA_ONNX_ENABLE_TESTS=OFF \
  -DSHERPA_ONNX_ENABLE_TTS=OFF -DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=OFF \
  -DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF -DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF
make -C $T/src/sherpa-onnx/build -j16 sherpa-onnx-vad-with-offline-asr

scripts/asr-eval/build-speech-analyzer.sh   # Apple SpeechAnalyzer CLI (macOS 26+)
```

## Run

```bash
cd frontend/src-tauri
A=../../scripts/asr-eval
NIXON_WER_EXTERNAL="apple=../../../asr-eval/bin/speech-analyzer;cohere-nano=$A/sherpa-asr.sh cohere;qwen3-0.6b=$A/sherpa-asr.sh qwen3" \
  cargo test --features metal --test asr_bakeoff -- --ignored --nocapture
```

References: `zoom-samples/<sample>/reference/{clip-*.m4a,reference.txt}`. The harness
refuses a reference that still has its `# DRAFT` line. Reports land in
`zoom-samples/bakeoff-results/`.
