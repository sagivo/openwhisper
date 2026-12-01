import AVFoundation
import SwiftUI

/// The first-run journey is intentionally the same sequence as Android:
/// download, permissions, spoken test, then unlock the main app.
struct OnboardingView: View {
    @Environment(\.scenePhase) private var scenePhase
    private enum Phase: Int {
        case models = 0, permissions, speech, complete
    }

    @State private var phase: Phase = .models
    @State private var progress: [String: Double] = [:]
    @State private var downloadError: String?
    @State private var micGranted = AVAudioSession.sharedInstance().recordPermission == .granted
    @State private var keyboardAcknowledged = false
    @State private var recording = false
    @State private var testing = false
    @State private var status = "Say “I’m ready to use OpenWhisper”, then tap stop."
    @State private var result: TranscriptionResult?
    @State private var showConfetti = false
    @State private var recorder = AudioRecorder()

    private let models = listModels()

    private var defaultModels: [ModelInfo] { models.filter { $0.isDefault } }
    private var allModelsReady: Bool {
        defaultModels.allSatisfy { CoreBridge.shared.isModelDownloaded($0) }
    }
    private var overallProgress: Double {
        let total = defaultModels.reduce(0.0) { $0 + Double($1.sizeBytes) }
        guard total > 0 else { return 0 }
        let done = defaultModels.reduce(0.0) { sum, model in
            sum + Double(model.sizeBytes) * (progress[model.id] ?? 0)
        }
        return min(max(done / total, 0), 1)
    }

    var onComplete: () -> Void

    var body: some View {
        ZStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text("🤫")
                        .font(.system(size: 48))
                    Text("A quieter way to speak")
                        .font(.system(size: 32, weight: .bold, design: .rounded))
                    Text("OpenWhisper listens on your device, turns your words into clear text, and keeps your audio private.")
                        .foregroundStyle(.secondary)
                        .font(.body)

                    Text("STEP \(min(phase.rawValue + 1, 4)) OF 4  ·  GET READY")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.tint)
                    Text("Give OpenWhisper its on-device models and permissions.")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)

                    switch phase {
                    case .models:
                        modelsStep
                    case .permissions:
                        permissionsStep
                    case .speech:
                        speechStep
                    case .complete:
                        completeStep
                    }
                }
                .padding(.horizontal, 24)
                .padding(.vertical, 32)
            }

            if phase == .complete && showConfetti {
                ConfettiView()
                    .allowsHitTesting(false)
            }
        }
        .background(Color(uiColor: .systemGroupedBackground))
        .task { await prepareModels() }
        .onChange(of: scenePhase) { newPhase in
            guard newPhase == .active else { return }
            micGranted = AVAudioSession.sharedInstance().recordPermission == .granted
        }
    }

    private var modelsStep: some View {
        OnboardingCard(title: "Preparing your private translator", subtitle: "The first setup downloads the default speech and language models. This only happens once.") {
            ProgressView(value: overallProgress)
            Text("\(Int(overallProgress * 100))% · \(defaultModels.filter { progress[$0.id] == 1 }.count) of \(defaultModels.count) models ready")
                .font(.footnote)
                .foregroundStyle(.secondary)
            ForEach(defaultModels, id: \.id) { model in
                VStack(alignment: .leading, spacing: 5) {
                    HStack {
                        Text(model.displayName).font(.subheadline.weight(.medium))
                        Spacer()
                        Text(progress[model.id] == 1 ? "Ready" : "\(Int((progress[model.id] ?? 0) * 100))%")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    ProgressView(value: progress[model.id] ?? 0)
                }
            }
            if let downloadError {
                Text(downloadError).font(.footnote).foregroundStyle(.red)
                Button("Try again") {
                    self.downloadError = nil
                    Task { await prepareModels() }
                }
                .buttonStyle(.bordered)
            }
        }
    }

    private var permissionsStep: some View {
        OnboardingCard(title: "Make it ready", subtitle: "Allow the microphone and enable the OpenWhisper keyboard so dictation works wherever you type.") {
            PermissionRow(title: "Microphone", detail: micGranted ? "Ready" : "Needed to hear you", ready: micGranted)
            if !micGranted {
                Button("Grant microphone access") {
                    if AVAudioSession.sharedInstance().recordPermission == .denied {
                        openSettings()
                    } else {
                        AVAudioSession.sharedInstance().requestRecordPermission { granted in
                            Task { @MainActor in micGranted = granted }
                        }
                    }
                }
            }
            PermissionRow(title: "OpenWhisper keyboard", detail: keyboardAcknowledged ? "Ready" : "Enable it in Settings", ready: keyboardAcknowledged)
            if !keyboardAcknowledged {
                Button("Open keyboard settings") { openSettings() }
                Button("I’ve enabled the keyboard") { keyboardAcknowledged = true }
                    .buttonStyle(.bordered)
            }
            if micGranted && keyboardAcknowledged {
                Button("Continue") { phase = .speech }
                    .buttonStyle(.borderedProminent)
            }
            Text("In Settings, choose General → Keyboard → Keyboards → Add New Keyboard → OpenWhisper. Turn on Full Access so the keyboard can use its on-device models.")
                .font(.footnote)
                .foregroundStyle(.secondary)
        }
    }

    private var speechStep: some View {
        OnboardingCard(title: "Say something out loud", subtitle: "This is a private test. Say a short sentence, then stop to see the translation appear here.") {
            Text(status).font(.subheadline).foregroundStyle(.secondary)
            Button {
                Task { await toggleRecording() }
            } label: {
                Label(recording ? "Stop listening" : "Start listening", systemImage: recording ? "stop.fill" : "mic.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .disabled(testing)
            if let result, !result.wasSilent, isUsableTranscript(result.raw) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("TRANSLATION").font(.caption.weight(.bold)).foregroundStyle(.tint)
                    Text(result.refined.isEmpty ? result.raw : result.refined).font(.title3)
                }
                .padding()
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.accentColor.opacity(0.1), in: RoundedRectangle(cornerRadius: 16))
            }
        }
    }

    private var completeStep: some View {
        OnboardingCard(title: "You’re ready", subtitle: "OpenWhisper heard you and returned a clear translation. The tutorial is complete.") {
            if let result {
                Text(result.refined.isEmpty ? result.raw : result.refined).font(.title3)
            }
            Button("Start using OpenWhisper", action: onComplete)
                .buttonStyle(.borderedProminent)
                .frame(maxWidth: .infinity)
        }
    }

    private func prepareModels() async {
        guard !allModelsReady else {
            CoreBridge.shared.syncModelPaths()
            phase = .permissions
            return
        }
        for model in defaultModels {
            if CoreBridge.shared.isModelDownloaded(model) {
                progress[model.id] = 1
                continue
            }
            progress[model.id] = 0
            do {
                try await ModelDownloader.download(model, to: CoreBridge.shared.localURL(for: model)) { value in
                    Task { @MainActor in progress[model.id] = value }
                }
                progress[model.id] = 1
            } catch {
                downloadError = error.localizedDescription
                return
            }
        }
        CoreBridge.shared.syncModelPaths()
        phase = .permissions
    }

    private func toggleRecording() async {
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
                result = nil
                status = "Listening… tap stop when you’re done."
            } catch {
                status = "Microphone unavailable: \(error.localizedDescription)"
            }
            return
        }

        recording = false
        testing = true
        status = "Transcribing your words…"
        let samples = recorder.stop()
        do {
            let res = try await Task.detached(priority: .userInitiated) {
                try CoreBridge.shared.dictate(samples) { event in
                    if event == .refining {
                        Task { @MainActor in status = "Polishing the translation…" }
                    }
                }
            }.value
            result = res
            if res.wasSilent || !isUsableTranscript(res.raw) {
                status = "I didn’t hear a clear sentence. Try once more."
            } else {
                status = "That worked — here’s your translation."
                phase = .complete
                showConfetti = true
            }
        } catch {
            status = "Couldn’t translate that: \(error.localizedDescription)"
        }
        testing = false
    }

    private func openSettings() {
        guard let url = URL(string: UIApplication.openSettingsURLString) else { return }
        UIApplication.shared.open(url)
    }
}

private func isUsableTranscript(_ text: String) -> Bool {
    let words = text.split(whereSeparator: { $0.isWhitespace })
    guard !words.isEmpty else { return false }

    let singleCharacterWords = words.filter { $0.count == 1 }.count
    if words.count >= 6 && singleCharacterWords >= 4 && singleCharacterWords * 2 >= words.count {
        return false
    }

    let letters = text.filter { $0.isLetter || $0.isNumber }
    guard letters.count >= 24 else { return true }
    let highestFrequency = letters.reduce(into: [Character: Int]()) { counts, character in
        counts[character, default: 0] += 1
    }.values.max() ?? 0
    return Double(highestFrequency) / Double(letters.count) <= 0.55
}

private struct OnboardingCard<Content: View>: View {
    let title: String
    let subtitle: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.title3.weight(.semibold))
            Text(subtitle).font(.subheadline).foregroundStyle(.secondary)
            content()
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background, in: RoundedRectangle(cornerRadius: 24))
    }
}

private struct PermissionRow: View {
    let title: String
    let detail: String
    let ready: Bool

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: ready ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(ready ? .green : .secondary)
            VStack(alignment: .leading) {
                Text(title).font(.subheadline.weight(.medium))
                Text(detail).font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

private struct ConfettiView: View {
    private let colors: [Color] = [.blue, .orange, .yellow, .green]

    var body: some View {
        TimelineView(.animation) { timeline in
            GeometryReader { geometry in
                let time = timeline.date.timeIntervalSinceReferenceDate
                ForEach(0..<28, id: \.self) { index in
                    let phase = (time * 0.55 + Double(index) / 28).truncatingRemainder(dividingBy: 1)
                    let x = geometry.size.width * CGFloat((index * 37 % 100)) / 100
                    let y = geometry.size.height * CGFloat(phase)
                    RoundedRectangle(cornerRadius: 2)
                        .fill(colors[index % colors.count])
                        .frame(width: 8, height: 14)
                        .rotationEffect(.degrees(Double(index * 17) + time * 180))
                        .position(x: x + CGFloat(sin(time + Double(index)) * 20), y: y)
                }
            }
        }
    }
}
