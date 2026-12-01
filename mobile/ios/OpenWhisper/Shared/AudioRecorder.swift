import AVFoundation

/// Captures 16 kHz mono Float32 via an AVAudioEngine tap — the exact format
/// the Rust core expects. The engine performs the sample-rate conversion
/// from the hardware input format.
final class AudioRecorder {
    enum RecorderError: LocalizedError {
        case noInputRoute
        case unsupportedFormat

        var errorDescription: String? {
            switch self {
            case .noInputRoute:
                return "No microphone input is available. Connect a microphone or try again on a physical device."
            case .unsupportedFormat:
                return "The microphone format is not supported by OpenWhisper."
            }
        }
    }

    private let engine = AVAudioEngine()
    private let targetFormat: AVAudioFormat
    private let maxSamples: Int
    private var buffer: [Float] = []
    private let lock = NSLock()
    private var running = false
    private var limitStopScheduled = false

    init(maxSeconds: Int = 60) {
        targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: 16_000,
            channels: 1,
            interleaved: false
        )!
        maxSamples = max(1, maxSeconds) * 16_000
    }

    var isRunning: Bool { running }

    func start(onLimitReached: @escaping () -> Void = {}) throws {
        guard !running else { return }
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .measurement, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try session.setActive(true)

        let input = engine.inputNode
        let sourceFormat = input.inputFormat(forBus: 0)
        guard sourceFormat.channelCount > 0, sourceFormat.sampleRate > 0 else {
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw RecorderError.noInputRoute
        }
        guard let converter = AVAudioConverter(from: sourceFormat, to: targetFormat) else {
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw RecorderError.unsupportedFormat
        }

        lock.lock()
        buffer.removeAll(keepingCapacity: true)
        limitStopScheduled = false
        lock.unlock()

        input.installTap(onBus: 0, bufferSize: 4096, format: sourceFormat) { [weak self] pcmBuffer, _ in
            guard let self else { return }
            let ratio = self.targetFormat.sampleRate / sourceFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(pcmBuffer.frameLength) * ratio) + 1
            guard let converted = AVAudioPCMBuffer(
                pcmFormat: self.targetFormat,
                frameCapacity: capacity
            ) else { return }

            var supplied = false
            var conversionError: NSError?
            let status = converter.convert(to: converted, error: &conversionError) { _, inputStatus in
                if supplied {
                    inputStatus.pointee = .noDataNow
                    return nil
                }
                supplied = true
                inputStatus.pointee = .haveData
                return pcmBuffer
            }
            guard status != .error, let channels = converted.floatChannelData else { return }
            let frames = Int(converted.frameLength)
            let slice = Array(UnsafeBufferPointer(start: channels[0], count: frames))
            var reachedLimit = false
            self.lock.lock()
            let remaining = self.maxSamples - self.buffer.count
            if remaining > 0 {
                self.buffer.append(contentsOf: slice.prefix(remaining))
            }
            if self.buffer.count >= self.maxSamples && !self.limitStopScheduled {
                self.limitStopScheduled = true
                reachedLimit = true
            }
            self.lock.unlock()

            if reachedLimit {
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.running else { return }
                    self.stopHardware()
                    onLimitReached()
                }
            }
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            input.removeTap(onBus: 0)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
            throw error
        }
        running = true
    }

    /// Stop and return everything captured so far.
    func stop() -> [Float] {
        stopHardware()
        lock.lock()
        let out = buffer
        buffer.removeAll(keepingCapacity: true)
        lock.unlock()
        return out
    }

    private func stopHardware() {
        guard running else { return }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        running = false
    }
}
