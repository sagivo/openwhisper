import SwiftUI

/// In-app dictation: the reliable full-model path (main app has a normal
/// memory budget, unlike the keyboard extension).
struct DictateView: View {
    @State private var recorder = AudioRecorder()
    @State private var recording = false
    @State private var status = "Tap the mic, speak, tap again."
    @State private var result: TranscriptionResult?
    @State private var busy = false

    var body: some View {
        NavigationStack {
            VStack(spacing: 24) {
                Text(status)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)

                Button {
                    Task { await toggle() }
                } label: {
                    Image(systemName: recording ? "stop.circle.fill" : "mic.circle.fill")
                        .resizable()
                        .frame(width: 110, height: 110)
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(recording ? Color.red : Color.accentColor)
                }
                .disabled(busy)

                if let result {
                    if result.wasSilent {
                        Text("Heard only silence.").foregroundStyle(.secondary)
                    } else {
                        if !result.refined.isEmpty {
                            Text(result.refined).font(.title3).padding(.top, 8)
                        } else {
                            Text(result.raw).font(.title3).padding(.top, 8)
                        }
                        HStack {
                            Button("Copy") {
                                UIPasteboard.general.string =
                                    result.refined.isEmpty ? result.raw : result.refined
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                }
                Spacer()
            }
            .padding()
            .navigationTitle("🤫 OpenWhisper")
        }
    }

    private func toggle() async {
        if !recording {
            do {
                try recorder.start {
                    Task { @MainActor in
                        if recording {
                            status = "Maximum length reached. Tap stop to transcribe."
                        }
                    }
                }
                recording = true
                status = "Recording… tap to stop."
                result = nil
            } catch {
                status = "Microphone unavailable: \(error.localizedDescription)"
            }
            return
        }

        recording = false
        busy = true
        status = "Transcribing…"
        let samples = recorder.stop()
        do {
            let res = try await Task.detached(priority: .userInitiated) {
                try CoreBridge.shared.dictate(samples) { event in
                    if event == .refining {
                        Task { @MainActor in status = "Refining…" }
                    }
                }
            }.value
            result = res
            status = res.raw.isEmpty ? "Nothing heard." : "Done."
        } catch {
            status = "Error: \(error.localizedDescription)"
        }
        busy = false
    }
}
