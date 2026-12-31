// Looks at the windows of a program: how large they are, how many colours are
// in them, and a rough picture of each in letters.  For the test on GitHub,
// where nobody sees the screen.  Ends with 1 when nothing is drawn.
//
//     swift look.swift <process id>
import AppKit

let owner = Int(CommandLine.arguments[1])!
let all = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
var drawn = false
for window in all where (window[kCGWindowOwnerPID as String] as? Int) == owner {
    let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
    let (width, height) = (bounds["Width"] ?? 0, bounds["Height"] ?? 0)
    let number = window[kCGWindowNumber as String] as? Int ?? 0
    let shown = window[kCGWindowIsOnscreen as String] as? Bool ?? false
    print("window \(number): \(Int(width)) x \(Int(height)), \(shown ? "shown" : "hidden")")
    if !shown || width < 100 || height < 100 { continue }
    let file = NSTemporaryDirectory() + "window-\(number).png"
    let capture = Process()
    capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    capture.arguments = ["-x", "-o", "-l", String(number), file]
    try capture.run()
    capture.waitUntilExit()
    guard let data = FileManager.default.contents(atPath: file), let picture = NSBitmapImageRep(data: data) else {
        print("  no picture of it")
        continue
    }
    var colours = Set<Int>()
    let (columns, rows) = (110, 40)
    for row in 0..<rows {
        var line = ""
        for column in 0..<columns {
            // The brightest of a few points, so that thin letters are seen.
            var brightest = 0.0
            for part in 0..<6 {
                let x = (column * 6 + part) * picture.pixelsWide / (columns * 6)
                let y = (row * 6 + part) * picture.pixelsHigh / (rows * 6)
                guard let colour = picture.colorAt(x: x, y: y)?.usingColorSpace(.deviceRGB) else { continue }
                let (red, green, blue) = (colour.redComponent, colour.greenComponent, colour.blueComponent)
                colours.insert(Int(red * 255) << 16 | Int(green * 255) << 8 | Int(blue * 255))
                brightest = max(brightest, (red + green + blue) / 3)
            }
            line.append(Array(" .:-=+*#%@")[min(9, Int(brightest * 10))])
        }
        print("  |\(line)|")
    }
    print("  \(picture.pixelsWide) x \(picture.pixelsHigh) pixels, \(colours.count) colours")
    drawn = drawn || colours.count > 30
}
exit(drawn ? 0 : 1)
