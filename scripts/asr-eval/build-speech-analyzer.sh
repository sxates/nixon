#!/usr/bin/env bash
# specs/0094: build the eval-only Apple SpeechAnalyzer CLI into $ASR_EVAL_TOOLS/bin.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tools="${ASR_EVAL_TOOLS:-$here/../../../asr-eval}"
mkdir -p "$tools/bin"
swiftc -O -parse-as-library -target arm64-apple-macos26.0 \
  "$here/speech-analyzer/main.swift" -o "$tools/bin/speech-analyzer"
echo "built $tools/bin/speech-analyzer"
