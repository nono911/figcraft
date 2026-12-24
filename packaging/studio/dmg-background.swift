// Finder draws the two icons and their labels over this artwork.
import AppKit

let width = 620, height = 354
func color(_ hex: Int) -> NSColor {
    NSColor(srgbRed: CGFloat(hex >> 16) / 255, green: CGFloat((hex >> 8) & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: 1)
}
func label(_ text: String, at y: CGFloat, size: CGFloat, weight: NSFont.Weight, ink: Int) {
    let attributes: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color(ink)]
    let line = NSAttributedString(string: text, attributes: attributes)
    line.draw(at: CGPoint(x: (CGFloat(width) - line.size().width) / 2, y: y))
}
for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width * scale, pixelsHigh: height * scale,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)!
    let context = NSGraphicsContext.current!.cgContext
    context.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
    let bounds = NSRect(x: 0, y: 0, width: width, height: height)
    NSGradient(starting: color(0xe0f8ee), ending: color(0xfafcfb))!.draw(in: bounds, angle: 80)
    color(0xbde5d5).setStroke()
    for i in 0..<11 {
        let d = CGFloat(i * 12)
        let path = NSBezierPath(ovalIn: NSRect(x: -394-d, y: -261-d, width: 402+2*d, height: 395+2*d))
        path.lineWidth = 0.75
        path.stroke()
    }
    label("Install FigCraft Studio", at: 274, size: 27, weight: .bold, ink: 0x103b32)
    label("Drag the app to Applications, then open it from there.", at: 245,
          size: 15, weight: .regular, ink: 0x33584f)
    let arrow = NSBezierPath()
    arrow.move(to: CGPoint(x: 280, y: 151))
    arrow.line(to: CGPoint(x: 340, y: 151))
    arrow.move(to: CGPoint(x: 322, y: 169))
    arrow.line(to: CGPoint(x: 340, y: 151))
    arrow.line(to: CGPoint(x: 322, y: 133))
    arrow.lineWidth = 5
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    color(0x14735a).setStroke()
    arrow.stroke()
    NSGraphicsContext.restoreGraphicsState()
    let suffix = scale == 1 ? ".png" : "@2x.png"
    try bitmap.representation(using: .png, properties: [:])!.write(
        to: URL(fileURLWithPath: CommandLine.arguments[1] + suffix))
}
