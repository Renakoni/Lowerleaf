// Redraw the 64 px document mark from assets/lowerleaf.ico at each Dock scale.
import AppKit

let folder = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = size * scale
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels,
            pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
            isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: bitmap)!.cgContext
        let factor = CGFloat(pixels) / 1024
        context.scaleBy(x: factor, y: factor)
        let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
        let path = CGPath(roundedRect: tile, cornerWidth: 184, cornerHeight: 184, transform: nil)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -14 * factor), blur: 26 * factor,
                          color: CGColor(gray: 0, alpha: 0.24))
        context.setFillColor(CGColor(red: 0.10, green: 0.40, blue: 0.33, alpha: 1))
        context.addPath(path)
        context.fillPath()
        context.restoreGState()
        context.setFillColor(CGColor(red: 0.97, green: 0.98, blue: 0.91, alpha: 1))
        context.addLines(between: [CGPoint(x: 310, y: 765), CGPoint(x: 714, y: 765),
            CGPoint(x: 714, y: 366), CGPoint(x: 607, y: 259), CGPoint(x: 310, y: 259)])
        context.fillPath()
        context.setFillColor(CGColor(red: 0.66, green: 0.83, blue: 0.74, alpha: 1))
        context.addLines(between: [CGPoint(x: 607, y: 366), CGPoint(x: 714, y: 366), CGPoint(x: 607, y: 259)])
        context.fillPath()
        context.setFillColor(CGColor(red: 0.10, green: 0.40, blue: 0.33, alpha: 1))
        for (row, width) in [265, 216, 159].enumerated() {
            context.fill(CGRect(x: 378, y: 596 - row * 100, width: width, height: 42))
        }
        let file = "icon_\(size)x\(size)\(scale == 2 ? "@2x" : "").png"
        try bitmap.representation(using: .png, properties: [:])!.write(to: folder.appendingPathComponent(file))
    }
}
