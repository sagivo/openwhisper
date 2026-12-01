import Foundation

/// Streams a model from Hugging Face to the App Group models dir with
/// progress, via a URLSession download task (AsyncBytes is byte-at-a-time —
/// far too slow for multi-hundred-MB GGUFs).
enum ModelDownloader {
    enum DownloadError: LocalizedError {
        case badStatus(Int)
        case incomplete(expected: Int64, actual: Int64)
        var errorDescription: String? {
            switch self {
            case .badStatus(let code): return "Download failed: HTTP \(code)"
            case .incomplete(let expected, let actual):
                return "Download was incomplete (\(actual) of at least \(expected) bytes)."
            }
        }
    }

    static func download(
        _ info: ModelInfo,
        to destination: URL,
        progress: @escaping (Double) -> Void
    ) async throws {
        let fileManager = FileManager.default
        try fileManager.createDirectory(
            at: destination.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        // Keep an existing model in place until the replacement has fully
        // downloaded. A failed retry must not take a working model offline.

        let staged = destination.deletingLastPathComponent()
            .appendingPathComponent(".\(destination.lastPathComponent).\(UUID().uuidString).part")
        let delegate = Delegate(progress: progress, stagedURL: staged)
        defer {
            delegate.finish()
            try? fileManager.removeItem(at: staged)
        }
        let session = URLSession(configuration: .default, delegate: delegate, delegateQueue: nil)

        let (tmp, response): (URL, URLResponse) = try await withCheckedThrowingContinuation { cont in
            delegate.onCompletion = { result in cont.resume(with: result) }
            let task = session.downloadTask(with: URL(string: info.url)!)
            task.resume()
        }

        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
            try? fileManager.removeItem(at: tmp)
            let code = (response as? HTTPURLResponse)?.statusCode ?? -1
            throw DownloadError.badStatus(code)
        }

        let minimumBytes = Int64(Double(info.sizeBytes) * 0.95)
        let actualBytes = (try? fileManager.attributesOfItem(atPath: tmp.path)[.size] as? NSNumber)?.int64Value ?? 0
        guard actualBytes >= minimumBytes else {
            throw DownloadError.incomplete(expected: minimumBytes, actual: actualBytes)
        }

        // URLSession gives us a temporary file. `replaceItemAt` requires an
        // existing destination, so move on first install and replace on a
        // retry.
        if fileManager.fileExists(atPath: destination.path) {
            try fileManager.removeItem(at: destination)
        }
        try fileManager.moveItem(at: tmp, to: destination)
    }

    private final class Delegate: NSObject, URLSessionDownloadDelegate {
        let progress: (Double) -> Void
        let stagedURL: URL
        var onCompletion: ((Result<(URL, URLResponse), Error>) -> Void)?
        private var finished = false

        init(progress: @escaping (Double) -> Void, stagedURL: URL) {
            self.progress = progress
            self.stagedURL = stagedURL
        }

        func finish() {
            finished = true
        }

        func urlSession(
            _ session: URLSession,
            downloadTask: URLSessionDownloadTask,
            didWriteData bytesWritten: Int64,
            totalBytesWritten: Int64,
            totalBytesExpectedToWrite: Int64
        ) {
            guard totalBytesExpectedToWrite > 0 else { return }
            progress(Double(totalBytesWritten) / Double(totalBytesExpectedToWrite))
        }

        func urlSession(
            _ session: URLSession,
            downloadTask: URLSessionDownloadTask,
            didFinishDownloadingTo location: URL
        ) {
            guard !finished else { return }
            do {
                let fileManager = FileManager.default
                if fileManager.fileExists(atPath: stagedURL.path) {
                    try fileManager.removeItem(at: stagedURL)
                }
                // URLSession owns `location` and removes it after this
                // callback returns. Stage it before resuming the async task.
                try fileManager.moveItem(at: location, to: stagedURL)
                finished = true
                onCompletion?(.success((stagedURL, downloadTask.response ?? URLResponse())))
            } catch {
                finished = true
                onCompletion?(.failure(error))
            }
        }

        func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
            guard let error, !finished else { return }
            finished = true
            onCompletion?(.failure(error))
        }
    }
}
