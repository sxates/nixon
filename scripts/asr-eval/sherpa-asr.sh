#!/usr/bin/env bash
# specs/0094: run a sherpa-onnx model on a 16 kHz mono WAV and print only the transcript.
# Long audio is cut by Silero VAD into ≤10 s speech segments (the LLM-decoder models take
# ~30 s per call at most), the same front end sherpa-onnx documents for long files.
#
#   sherpa-asr.sh <cohere|qwen3> <file.wav>
#
# Tools and models live in $ASR_EVAL_TOOLS (default: asr-eval/ beside the repo). A
# source build at $ASR_EVAL_TOOLS/src/sherpa-onnx/build/bin wins over the v2.0.4 release,
# because Cohere Transcribe 2.0 Nano needs runtime support newer than 2.0.4.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tools="${ASR_EVAL_TOOLS:-$here/../../../asr-eval}"
engine="${1:?usage: sherpa-asr.sh <cohere|qwen3> <file.wav>}"
wav="${2:?usage: sherpa-asr.sh <cohere|qwen3> <file.wav>}"

bin="$tools/src/sherpa-onnx/build/bin"
[[ -x "$bin/sherpa-onnx-vad-with-offline-asr" ]] || bin="$tools/bin/sherpa-onnx-v2.0.4-osx-arm64-shared/bin"

case "$engine" in
  cohere)
    m="$tools/cohere/sherpa-onnx-cohere-transcribe-2.0-nano-int8"
    model=(--tokens="$m/tokens.txt"
           --cohere-transcribe-encoder="$m/cohere-encoder.int8.onnx"
           --cohere-transcribe-decoder="$m/cohere-decoder.int8.onnx"
           --cohere-transcribe-language=en) ;;
  qwen3)
    m="$tools/qwen3/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25"
    model=(--qwen3-asr-conv-frontend="$m/conv_frontend.onnx"
           --qwen3-asr-encoder="$m/encoder.int8.onnx"
           --qwen3-asr-decoder="$m/decoder.int8.onnx"
           --qwen3-asr-tokenizer="$m/tokenizer"
           --qwen3-asr-max-new-tokens=512) ;;
  *) echo "unknown engine: $engine" >&2; exit 2 ;;
esac

# stdout lines look like "12.345 -- 18.900: text"; keep the text. sherpa's own log goes to
# $TMPDIR/sherpa-asr-<engine>.log (read it when the harness reports a failure).
"$bin/sherpa-onnx-vad-with-offline-asr" \
  --silero-vad-model="$tools/vad/silero_vad.onnx" \
  --silero-vad-threshold=0.2 --silero-vad-min-speech-duration=0.25 \
  --silero-vad-min-silence-duration=0.25 --silero-vad-max-speech-duration=10 \
  --num-threads="${ASR_EVAL_THREADS:-8}" "${model[@]}" "$wav" 2>"${TMPDIR:-/tmp}/sherpa-asr-$engine.log" \
  | sed -E 's/^[0-9.]+ -- [0-9.]+: ?//'
