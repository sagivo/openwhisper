import Foundation

/// Singleton bridge to the shared Rust core. Config is persisted as JSON in
/// UserDefaults (App Group–scoped so the keyboard extension shares it), and
/// models live in the App Group container so both processes can read them.
final class CoreBridge {
    static let appGroupID = "group.dev.openwhisper.mobile"
    static let shared = CoreBridge()

    private(set) var pipeline: DictationPipeline
    private let defaults: UserDefaults

    init(appGroup: Bool = true) {
        defaults = UserDefaults(suiteName: CoreBridge.appGroupID) ?? .standard
        pipeline = DictationPipeline(config: CoreBridge.loadConfig(from: defaults))
    }

    static var modelsDir: URL {
        let base = FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: appGroupID)
            ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let dir = base.appendingPathComponent("models", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    var config: Config {
        get { CoreBridge.loadConfig(from: defaults) }
        set {
            if let data = CoreBridge.encodeConfig(newValue) {
                defaults.set(data, forKey: "config")
            }
            pipeline.updateConfig(config: newValue)
        }
    }

    var tutorialComplete: Bool {
        get { defaults.bool(forKey: "tutorialComplete") }
        set { defaults.set(newValue, forKey: "tutorialComplete") }
    }

    /// Fill model paths from the models dir and push into the pipeline.
    func syncModelPaths() {
        var cfg = config
        cfg = autoPopulateModelPaths(config: cfg, modelsDir: CoreBridge.modelsDir.path)
        config = cfg
    }

    func isModelDownloaded(_ info: ModelInfo) -> Bool {
        let url = CoreBridge.modelsDir.appendingPathComponent(info.fileName)
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
              let size = attributes[.size] as? NSNumber else { return false }
        return size.int64Value >= Int64(Double(info.sizeBytes) * 0.95)
    }

    func localURL(for info: ModelInfo) -> URL {
        CoreBridge.modelsDir.appendingPathComponent(info.fileName)
    }

    /// Run a finished recording through the pipeline. Blocking — call from a
    /// background task.
    func dictate(
        _ samples: [Float],
        progress: ((PipelineEvent) -> Void)? = nil
    ) throws -> TranscriptionResult {
        let listener: ProgressListenerHolder? = progress.map { ProgressListenerHolder($0) }
        return try pipeline.transcribe(samples: samples, listener: listener)
    }

    func unload() {
        pipeline.unload()
    }
}

/// Adapts a Swift closure to the UniFFI callback interface.
final class ProgressListenerHolder: ProgressListener, @unchecked Sendable {
    private let handler: (PipelineEvent) -> Void
    init(_ handler: @escaping (PipelineEvent) -> Void) { self.handler = handler }
    func onEvent(event: PipelineEvent) { handler(event) }
}

private extension CoreBridge {
    static func loadConfig(from defaults: UserDefaults) -> Config {
        if let data = defaults.data(forKey: "config"),
           let cfg = decodeConfig(data) {
            return cfg
        }
        var cfg = defaultConfig()
        cfg = autoPopulateModelPaths(config: cfg, modelsDir: CoreBridge.modelsDir.path)
        return cfg
    }

    // UniFFI records are not Codable — persist field-by-field via
    // JSONSerialization so the schema stays human-inspectable.
    static func encodeConfig(_ c: Config) -> Data? {
        let dict: [String: Any] = [
            "whisperModelPath": c.whisperModelPath,
            "llmModelPath": c.llmModelPath,
            "refinePrompt": c.refinePrompt,
            "useLlmRefinement": c.useLlmRefinement,
            "language": c.language,
            "fastPaste": c.fastPaste,
            "maxRecordingSeconds": c.maxRecordingSeconds,
            "inferenceThreads": c.inferenceThreads,
        ]
        return try? JSONSerialization.data(withJSONObject: dict)
    }

    static func decodeConfig(_ data: Data) -> Config? {
        guard let d = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        var c = defaultConfig()
        if let v = d["whisperModelPath"] as? String { c.whisperModelPath = v }
        if let v = d["llmModelPath"] as? String { c.llmModelPath = v }
        if let v = d["refinePrompt"] as? String { c.refinePrompt = v }
        if let v = d["useLlmRefinement"] as? Bool { c.useLlmRefinement = v }
        if let v = d["language"] as? String { c.language = v }
        if let v = d["fastPaste"] as? Bool { c.fastPaste = v }
        if let v = d["maxRecordingSeconds"] as? NSNumber { c.maxRecordingSeconds = v.uint32Value }
        if let v = d["inferenceThreads"] as? NSNumber { c.inferenceThreads = v.uint32Value }
        return c
    }
}
