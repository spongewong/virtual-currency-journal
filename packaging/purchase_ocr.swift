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
    return (request.results ?? [])
        .sorted { lhs, rhs in lhs.boundingBox.midY > rhs.boundingBox.midY }
        .compactMap { $0.topCandidates(1).first?.string }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
app.activate(ignoringOtherApps: true)
let picker = NSOpenPanel()
picker.title = "选择现货买入截图"
picker.allowedFileTypes = ["png", "jpg", "jpeg", "bmp", "tif", "tiff", "heic"]
picker.canChooseDirectories = false
picker.allowsMultipleSelection = false
guard picker.runModal() == .OK, let url = picker.url else { exit(0) }
do {
    let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    if size > 30 * 1024 * 1024 { exit(5) }
    let lines = try recognize(url)
    if lines.isEmpty { exit(6) }
    print(lines.joined(separator: "\n"))
} catch {
    exit(4)
}
