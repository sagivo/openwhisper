import AVFoundation
import UIKit

/// The OpenWhisper dictation keyboard.
///
/// Runs inference *inside the extension process*, which has a tight memory
/// budget, so it intentionally uses the small models (Whisper tiny +
/// LFM2-350M) downloaded by the main app. If they are missing it falls back
/// to raw Whisper with whatever STT model exists. In-app dictation uses the
/// full-size models.
final class KeyboardViewController: UIInputViewController {

    private let recorder = AudioRecorder()
    private var keyboardPipeline: DictationPipeline?
    private var recording = false
    private var micButton: UIButton!

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        loadKeyboardPipelineIfNeeded()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        if recording {
            recording = false
            _ = recorder.stop()
        }
        // Free the extension's memory budget when the keyboard hides.
        keyboardPipeline?.unload()
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        setupKeyboard()
    }

    // MARK: - UI

    private func setupKeyboard() {
        let stack = UIStackView()
        stack.axis = .vertical
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 8),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -8),
            stack.topAnchor.constraint(equalTo: view.topAnchor, constant: 8),
            stack.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -8),
        ])

        let row = UIStackView()
        row.axis = .horizontal
        row.spacing = 8
        row.distribution = .fillEqually

        func key(_ title: String, action: Selector) -> UIButton {
            let b = UIButton(type: .system)
            b.setTitle(title, for: .normal)
            b.titleLabel?.font = .systemFont(ofSize: 17)
            b.backgroundColor = .secondarySystemBackground
            b.layer.cornerRadius = 8
            b.addTarget(self, action: action, for: .touchUpInside)
            return b
        }

        row.addArrangedSubview(key("🌐", action: #selector(nextKeyboard)))
        row.addArrangedSubview(key("space", action: #selector(spaceKey)))
        row.addArrangedSubview(key("⌫", action: #selector(backspace)))
        row.addArrangedSubview(key("↵", action: #selector(returnKey)))

        micButton = key("🎙  Tap to dictate", action: #selector(toggleRecording))
        micButton.titleLabel?.font = .systemFont(ofSize: 18, weight: .medium)
        micButton.heightAnchor.constraint(equalToConstant: 54).isActive = true

        stack.addArrangedSubview(row)
        stack.addArrangedSubview(micButton)
    }

    @objc private func nextKeyboard() {
        advanceToNextInputMode()
    }

    @objc private func spaceKey() {
        textDocumentProxy.insertText(" ")
    }

    @objc private func backspace() {
        textDocumentProxy.deleteBackward()
    }

    @objc private func returnKey() {
        textDocumentProxy.insertText("\n")
    }

    // MARK: - Dictation

    @objc private func toggleRecording() {
        if !recording {
            guard recorderAvailable() else { return }
            do {
                try recorder.start { [weak self] in
                    guard let self, self.recording else { return }
                    self.micButton.setTitle("Maximum reached — tap stop", for: .normal)
                }
                recording = true
                micButton.setTitle("●  Listening… tap to stop", for: .normal)
            } catch {
                status("Microphone unavailable: \(error.localizedDescription)")
            }
            return
        }

        recording = false
        micButton.setTitle("Transcribing…", for: .normal)
        let samples = recorder.stop()
        let pipeline = keyboardPipeline

        Task.detached(priority: .userInitiated) { [weak self] in
            guard let self, let pipeline else { return }
            do {
                let result = try pipeline.transcribe(samples: samples, listener: nil)
                await MainActor.run {
                    self.insert(result: result)
                    self.micButton.setTitle("🎙  Tap to dictate", for: .normal)
                }
            } catch {
                await MainActor.run {
                    self.status("Dictation failed: \(error.localizedDescription)")
                    self.micButton.setTitle("🎙  Tap to dictate", for: .normal)
                }
            }
        }
    }

    private func insert(result: TranscriptionResult) {
        if result.raw.isEmpty {
            status("Heard only silence")
            return
        }
        // The extension blocks the whole pipeline before inserting, so we
        // land the best text we have in one shot (refined when available).
        let cfg = CoreBridge.shared.config
        let text = cfg.fastPaste && !result.refined.isEmpty ? result.refined : result.raw
        textDocumentProxy.insertText(text)
    }

    // MARK: - Model selection for the extension's memory budget

    private func loadKeyboardPipelineIfNeeded() {
        guard keyboardPipeline == nil else { return }
        let catalog = listModels()
        var cfg = CoreBridge.shared.config

        // Prefer the small models; fall back to whatever the app configured.
        if let tiny = catalog.first(where: { $0.id == "whisper-tiny-en-q5_1" }),
           CoreBridge.shared.isModelDownloaded(tiny) {
            cfg.whisperModelPath = CoreBridge.shared.localURL(for: tiny).path
        }
        if let small = catalog.first(where: { $0.id == "lfm2-350m-q4_k_m" }),
           CoreBridge.shared.isModelDownloaded(small) {
            cfg.llmModelPath = CoreBridge.shared.localURL(for: small).path
        } else if !cfg.llmModelPath.isEmpty {
            // A 700M refiner may not fit the extension budget; only keep it
            // if it was explicitly the small one, else disable refinement.
            let usingSmall = cfg.llmModelPath.contains("350M")
            if !usingSmall { cfg.llmModelPath = "" }
        }
        cfg.useLlmRefinement = !cfg.llmModelPath.isEmpty

        keyboardPipeline = DictationPipeline(config: cfg)
    }

    private func recorderAvailable() -> Bool {
        let session = AVAudioSession.sharedInstance()
        switch session.recordPermission {
        case .granted:
            return true
        case .undetermined:
            session.requestRecordPermission { [weak self] granted in
                DispatchQueue.main.async {
                    self?.status(granted ? "Tap the mic again." : "Microphone access denied.")
                }
            }
            return false
        case .denied:
            status("Microphone denied. Enable the keyboard's Full Access and mic in Settings.")
            return false
        @unknown default:
            return false
        }
    }

    private func status(_ text: String) {
        micButton.setTitle(text, for: .normal)
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5) { [weak self] in
            guard let self, !self.recording else { return }
            self.micButton.setTitle("🎙  Tap to dictate", for: .normal)
        }
    }
}
