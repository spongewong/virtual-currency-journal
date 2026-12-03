import AppKit
import Foundation
import Vision

func recognize(_ image: URL) throws -> [String] {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    let supported = try VNRecognizeTextRequest.supportedRecognitionLanguages(
        for: .accurate, revision: request.revision
    )
    let languages = ["zh-Hans", "zh-Hant", "en-US"].filter { supported.contains($0) }
    if !languages.isEmpty {
        request.recognitionLanguages = languages
    }
    try VNImageRequestHandler(url: image, options: [:]).perform([request])
    let observations = (request.results ?? [])
        .sorted { lhs, rhs in lhs.boundingBox.midY > rhs.boundingBox.midY }
    var rows: [[VNRecognizedTextObservation]] = []
    for observation in observations {
        if let first = rows.last?.first,
           first.boundingBox.midY - observation.boundingBox.midY <=
               max(first.boundingBox.height, observation.boundingBox.height) * 0.50 {
            rows[rows.count - 1].append(observation)
        } else {
            rows.append([observation])
        }
    }
    let table = rows.map { row in
        row.sorted { $0.boundingBox.minX < $1.boundingBox.minX }
            .compactMap { $0.topCandidates(1).first?.string }
            .joined(separator: "\t")
    }
    return observations.compactMap { $0.topCandidates(1).first?.string } + ["===OCR TABLE==="] + table
}

func processImage(_ url: URL) throws -> Int32 {
    let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    if size > 30 * 1024 * 1024 { return 5 }
    let lines = try recognize(url)
    if lines.count <= 1 { return 6 }
    print(lines.joined(separator: "\n"))
    return 0
}

func run() throws -> Int32 {
    if CommandLine.arguments.contains("--capture") {
        let file = FileManager.default.temporaryDirectory
            .appendingPathComponent("diary-snip-\(UUID().uuidString).png")
        defer { try? FileManager.default.removeItem(at: file) }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        process.arguments = ["-i", "-x", file.path]
        do { try process.run() } catch { return 8 }
        process.waitUntilExit()
        if process.terminationStatus != 0 { return 8 }
        guard FileManager.default.fileExists(atPath: file.path) else { return 0 }
        return try processImage(file)
    }
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    app.activate(ignoringOtherApps: true)
    let picker = NSOpenPanel()
    picker.title = "选择现货成交截图"
    picker.allowedFileTypes = ["png", "jpg", "jpeg", "bmp", "tif", "tiff", "heic"]
    picker.canChooseDirectories = false
    picker.allowsMultipleSelection = false
    guard picker.runModal() == .OK, let url = picker.url else { return 0 }
    return try processImage(url)
}

do {
    exit(try run())
} catch {
    exit(4)
}
