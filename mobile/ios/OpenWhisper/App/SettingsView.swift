import SwiftUI

struct SettingsView: View {
    @State private var config: Config = CoreBridge.shared.config
    @State private var prompt: String = CoreBridge.shared.config.refinePrompt

    var body: some View {
        NavigationStack {
            Form {
                Section("Refinement") {
                    Toggle("Refine with local AI", isOn: bind(\.useLlmRefinement))
                    Toggle("Fast paste (raw first, then refined)", isOn: bind(\.fastPaste))
                }
                Section("Language") {
                    Picker("Language", selection: bind(\.language)) {
                        Text("Auto-detect").tag("auto")
                        Text("English").tag("en")
                    }
                    Text("The bundled Whisper models currently support English speech.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                Section("Refine prompt") {
                    TextEditor(text: $prompt)
                        .frame(minHeight: 120)
                        .font(.caption)
                    Button("Save prompt") {
                        config.refinePrompt = prompt
                        CoreBridge.shared.config = config
                    }
                }
                Section("Memory") {
                    Button("Unload models from memory") {
                        CoreBridge.shared.unload()
                    }
                }
                Section("Keyboard") {
                    Text(
                        "The dictation keyboard uses Whisper tiny + LFM2-350M to stay " +
                        "inside the extension memory budget. In-app dictation uses the " +
                        "full-size models you downloaded."
                    )
                    .font(.footnote)
                }
            }
            .navigationTitle("Settings")
        }
    }

    private func bind(_ keyPath: WritableKeyPath<Config, Bool>) -> Binding<Bool> {
        Binding(
            get: { config[keyPath: keyPath] },
            set: {
                config[keyPath: keyPath] = $0
                CoreBridge.shared.config = config
            }
        )
    }

    private func bind(_ keyPath: WritableKeyPath<Config, String>) -> Binding<String> {
        Binding(
            get: { config[keyPath: keyPath] },
            set: {
                config[keyPath: keyPath] = $0
                CoreBridge.shared.config = config
            }
        )
    }
}
