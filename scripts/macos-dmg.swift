// Finder supplies both draggable icons and their localized labels.
import AppKit

let output = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
let build = CommandLine.arguments[2]
let ink = NSColor(srgbRed: 0.12, green: 0.18, blue: 0.18, alpha: 1)
let green = NSColor(srgbRed: 0.07, green: 0.42, blue: 0.35, alpha: 1)
let muted = NSColor(srgbRed: 0.34, green: 0.41, blue: 0.42, alpha: 1)

func label(_ text: String, at y: CGFloat, size: CGFloat, weight: NSFont.Weight, color: NSColor) {
    let style: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color
    ]
    let string = text as NSString
    let bounds = string.size(withAttributes: style)
    string.draw(at: NSPoint(x: round(320 - bounds.width / 2), y: round(y - bounds.height / 2)),
                withAttributes: style)
}

for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 640 * scale,
        pixelsHigh: 360 * scale, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    let graphics = NSGraphicsContext(bitmapImageRep: bitmap)!
    NSGraphicsContext.current = graphics
    let context = graphics.cgContext
    context.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
    NSColor(srgbRed: 0.96, green: 0.975, blue: 0.97, alpha: 1).setFill()
    NSRect(x: 0, y: 0, width: 640, height: 360).fill()
    label("Lowerleaf", at: 314, size: 27, weight: .semibold, color: ink)
    label("\(build)   ·   Apple Silicon", at: 286, size: 13, weight: .regular, color: muted)
    context.setStrokeColor(green.cgColor)
    context.setLineWidth(3)
    context.setLineCap(.round)
    context.setLineJoin(.round)
    context.addLines(between: [CGPoint(x: 280, y: 190), CGPoint(x: 360, y: 190)])
    context.addLines(between: [CGPoint(x: 347, y: 203), CGPoint(x: 360, y: 190),
                               CGPoint(x: 347, y: 177)])
    context.strokePath()
    label("将 Lowerleaf 拖到「应用程序」文件夹", at: 62, size: 17, weight: .medium, color: green)
    label("Drag Lowerleaf to Applications", at: 36, size: 14, weight: .regular, color: muted)
    NSGraphicsContext.restoreGraphicsState()
    let file = scale == 2 ? "background@2x.png" : "background.png"
    try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent(file))
}
