import AppKit
import CoreImage
import Foundation
import UniformTypeIdentifiers
import Vision

struct TextBox {
    let text: String
    let x: Double
    let right: Double
    let midY: Double
    let height: Double
}

func makeRequest() throws -> VNRecognizeTextRequest {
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
    return request
}

func formatObservations(
    _ observations: [VNRecognizedTextObservation],
    width: Double,
    height: Double
) -> (detail: [String], table: [String]) {
    let boxes: [TextBox] = observations.compactMap { obs in
        guard let text = obs.topCandidates(1).first?.string, !text.isEmpty else { return nil }
        let box = obs.boundingBox
        return TextBox(
            text: text,
            x: Double(box.minX) * width,
            right: Double(box.maxX) * width,
            midY: Double(1.0 - box.midY) * height,
            height: Double(box.height) * height
        )
    }.sorted { lhs, rhs in
        if abs(lhs.midY - rhs.midY) <= 1.0 {
            return lhs.x < rhs.x
        }
        return lhs.midY < rhs.midY
    }

    var rows: [[TextBox]] = []
    for box in boxes {
        if let lastRow = rows.last, let anchor = lastRow.first {
            let avgY = lastRow.reduce(0.0) { $0 + $1.midY } / Double(lastRow.count)
            let maxH = max(anchor.height, box.height)
            if abs(box.midY - avgY) <= maxH * 0.55 {
                rows[rows.count - 1].append(box)
                continue
            }
        }
        rows.append([box])
    }

    let table: [String] = rows.map { row in
        let sorted = row.sorted { $0.x < $1.x }
        var pieces: [String] = []
        var previous: TextBox?
        for item in sorted {
            if let prev = previous {
                let gap = item.x - prev.right
                let refHeight = max(prev.height, item.height)
                pieces.append(gap > refHeight * 0.85 ? "\t" : " ")
            }
            pieces.append(item.text)
            previous = item
        }
        return pieces.joined()
    }
    return (boxes.map(\.text), table)
}

func recognizeImage(_ ciImage: CIImage) throws -> (detail: [String], table: [String]) {
    let normalized = ciImage.transformed(
        by: CGAffineTransform(
            translationX: -ciImage.extent.origin.x,
            y: -ciImage.extent.origin.y
        )
    )
    let width = max(1.0, Double(normalized.extent.width))
    let height = max(1.0, Double(normalized.extent.height))
    let request = try makeRequest()
    try VNImageRequestHandler(ciImage: normalized, options: [:]).perform([request])
    return formatObservations(request.results ?? [], width: width, height: height)
}

func recognizeFallbackURL(_ url: URL) throws -> (detail: [String], table: [String]) {
    let request = try makeRequest()
    try VNImageRequestHandler(url: url, options: [:]).perform([request])
    return formatObservations(request.results ?? [], width: 1000.0, height: 1000.0)
}

func needsAlternatePass(_ tableText: String) -> Bool {
    let compact = tableText.replacingOccurrences(of: "\\s+", with: "", options: .regularExpression)
    let upper = compact.uppercased()
    let hasDirection =
        compact.contains("买入")
        || compact.contains("買入")
        || compact.contains("卖出")
        || compact.contains("賣出")
        || upper.contains("BUY")
        || upper.contains("SELL")
    if !hasDirection {
        return true
    }
    return compact.contains("成交均价")
        || compact.contains("成交均價")
        || compact.contains("订单详情")
        || compact.contains("訂單詳情")
        || compact.contains("历史委托")
        || compact.contains("歷史委託")
}

func processImage(_ url: URL) throws -> Int32 {
    let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    if size > 30 * 1024 * 1024 { return 5 }

    let loaded = CIImage(contentsOf: url, options: [.applyOrientationProperty: true])
    let primary: (detail: [String], table: [String])
    if let baseImage = loaded {
        primary = try recognizeImage(baseImage)
    } else {
        primary = try recognizeFallbackURL(url)
    }
    if primary.detail.isEmpty { return 6 }

    let tableText = primary.table.joined(separator: "\n")
    var output = primary.detail.joined(separator: "\n") + "\n===OCR TABLE===\n" + tableText

    if let baseImage = loaded, needsAlternatePass(tableText) {
        let boosted = baseImage
            .applyingFilter(
                "CIColorControls",
                parameters: [
                    kCIInputSaturationKey: 0.0,
                    kCIInputContrastKey: 1.45,
                ]
            )
            .applyingFilter(
                "CILanczosScaleTransform",
                parameters: [
                    kCIInputScaleKey: 0.80,
                    kCIInputAspectRatioKey: 1.0,
                ]
            )
        if let alt = try? recognizeImage(boosted), !alt.table.isEmpty {
            output += "\n===OCR CARD ALT===\n" + alt.table.joined(separator: "\n")
        }
    }

    print(output)
    return 0
}

func run() throws -> Int32 {
    let args = CommandLine.arguments
    if let index = args.firstIndex(of: "--file"), index + 1 < args.count {
        let path = args[index + 1]
        guard FileManager.default.fileExists(atPath: path) else { return 4 }
        return try processImage(URL(fileURLWithPath: path))
    }
    if args.contains("--capture") {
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
    app.finishLaunching()
    app.activate(ignoringOtherApps: true)
    let picker = NSOpenPanel()
    picker.title = "选择现货成交截图"
    picker.level = .modalPanel
    picker.canChooseFiles = true
    picker.canChooseDirectories = false
    picker.allowsMultipleSelection = false
    var allowed: [UTType] = [.png, .jpeg, .bmp, .tiff]
    if let heic = UTType(filenameExtension: "heic") {
        allowed.append(heic)
    }
    picker.allowedContentTypes = allowed
    guard picker.runModal() == .OK, let url = picker.url else { return 0 }
    return try processImage(url)
}

do {
    exit(try run())
} catch {
    exit(4)
}
