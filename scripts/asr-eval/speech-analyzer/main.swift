// specs/0094: Apple SpeechAnalyzer as an external engine for the ASR bake-off.
// Eval-only, never bundled. Reads an audio file, prints the final transcript on stdout.
//
// Build: scripts/asr-eval/build-speech-analyzer.sh   (macOS 26+)
// Use:   NIXON_WER_EXTERNAL='apple=<built binary>' cargo test ... --test asr_bakeoff
import AVFoundation
import Foundation
import Speech

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("speech-analyzer: \(message)\n".utf8))
    exit(1)
}

@main
struct SpeechAnalyzerCLI {
    static func main() async {
        let args = CommandLine.arguments
        guard args.count == 2 else { fail("usage: speech-analyzer <audio-file>") }
        do {
            guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) else {
                fail("en-US is not supported on this Mac")
            }
            // `.transcription`: final results only, no volatile partials; the offline
            // "accurate" configuration Apple documents for files.
            let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                FileHandle.standardError.write(Data("speech-analyzer: downloading the en-US model...\n".utf8))
                try await request.downloadAndInstall()
            }
            let analyzer = SpeechAnalyzer(modules: [transcriber])
            let file = try AVAudioFile(forReading: URL(fileURLWithPath: args[1]))

            let collector = Task {
                var parts: [String] = []
                for try await result in transcriber.results where result.isFinal {
                    parts.append(String(result.text.characters))
                }
                return parts.joined(separator: " ")
            }
            if let end = try await analyzer.analyzeSequence(from: file) {
                try await analyzer.finalizeAndFinish(through: end)
            } else {
                await analyzer.cancelAndFinishNow()
            }
            print(try await collector.value)
        } catch {
            fail("\(error)")
        }
    }
}
