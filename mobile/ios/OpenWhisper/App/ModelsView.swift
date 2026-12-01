import SwiftUI

struct ModelsView: View {
    @State private var models: [ModelInfo] = listModels()
    @State private var progress: [String: Double] = [:]
    @State private var errors: [String: String] = [:]
    @State private var refreshed = false

    var body: some View {
        NavigationStack {
            List {
                Section("How it works") {
                    Text(
                        "Models download once and live in the shared App Group container, " +
                        "so both the app and the dictation keyboard can use them."
                    )
                    .font(.footnote)
                }
                ForEach(models, id: \.id) { model in
                    row(model)
                }
            }
            .navigationTitle("Models")
            .refreshable { refreshed.toggle() }
        }
    }

    @ViewBuilder
    private func row(_ model: ModelInfo) -> some View {
        let downloaded = CoreBridge.shared.isModelDownloaded(model)
        VStack(alignment: .leading, spacing: 6) {
            Text(model.displayName).font(.headline)
            Text("\(model.fileName) · \(Int(model.sizeBytes / 1_000_000)) MB")
                .font(.caption)
                .foregroundStyle(.secondary)

            if let p = progress[model.id] {
                ProgressView(value: p)
            } else if downloaded {
                Label("Downloaded", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(.green)
                    .font(.caption)
            } else {
                Button("Download") {
                    Task { await download(model) }
                }
                .buttonStyle(.bordered)
            }

            if let e = errors[model.id] {
                Text(e).font(.caption).foregroundStyle(.red)
            }
        }
        .padding(.vertical, 4)
    }

    private func download(_ model: ModelInfo) async {
        errors[model.id] = nil
        progress[model.id] = 0
        do {
            try await ModelDownloader.download(
                model,
                to: CoreBridge.shared.localURL(for: model)
            ) { fraction in
                Task { @MainActor in progress[model.id] = fraction }
            }
            CoreBridge.shared.syncModelPaths()
        } catch {
            errors[model.id] = error.localizedDescription
        }
        progress[model.id] = nil
    }
}
