import AppKit

private struct Targets: Decodable {
  let mosaic: [Int]
  let highlight: [Int]
  let pick: [Int]

  func validate() throws {
    let width = 1640, height = 1120
    guard mosaic.count == 4, highlight.count == 4, pick.count == 2,
      (0..<width).contains(mosaic[0]), (0..<height).contains(mosaic[1]),
      mosaic[2] > 0, mosaic[2] <= width - mosaic[0],
      mosaic[3] > 0, mosaic[3] <= height - mosaic[1],
      (0..<width).contains(highlight[0]), (0..<height).contains(highlight[1]),
      (0..<width).contains(highlight[2]), (0..<height).contains(highlight[3]),
      (0..<width).contains(pick[0]), (0..<height).contains(pick[1])
    else { throw EngineError(message: "Invalid mosaic, highlight or pick coordinates") }
  }
}

/// Renders the actual editor hierarchy, including its native toolbar, into a bitmap.
/// Events are passed directly to this canvas. No window is shown and no event is posted.
@main @MainActor private struct Capture {
  let editor: EditorWindow
  let frame: NSView
  let output: URL

  static func main() async {
    do {
      try await run()
    } catch {
      FileHandle.standardError.write(Data("Capture failed: \(error.localizedDescription)\n".utf8))
      exit(1)
    }
  }

  private static func run() async throws {
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    app.appearance = NSAppearance(named: .aqua)
    let args = CommandLine.arguments.suffix(3).map { URL(fileURLWithPath: $0) }
    let targets = try JSONDecoder().decode(Targets.self, from: Data(contentsOf: args[1]))
    try targets.validate()
    try FileManager.default.createDirectory(at: args[2], withIntermediateDirectories: true)

    let editor = EditorWindow()
    guard let window = editor.window, let frame = window.contentView?.superview else {
      throw EngineError(message: "Cannot find the editor window frame")
    }
    // Keep all languages at a single document size, as after a manual resize.
    editor.windowDidEndLiveResize(Notification(name: NSWindow.didEndLiveResizeNotification))
    window.setFrame(CGRect(x: 0, y: 0, width: 860, height: 740), display: false)
    let capture = Capture(editor: editor, frame: frame, output: args[2])
    editor.session.load(args[0])
    try await capture.settle()
    guard editor.session.state?.size == CGSize(width: 1640, height: 1120),
      frame.bounds.size == CGSize(width: 860, height: 740),
      editor.canvas.transform.scale == 0.5
    else { throw EngineError(message: "Expected a 1640 × 1120 image at 2× capture scale") }
    print("Capturing \(args[0].lastPathComponent) at \(editor.canvas.zoomPercent)% zoom")
    try await capture.record(targets)
  }

  private func settle() async throws {
    while editor.session.busy { try await Task.sleep(for: .milliseconds(10)) }
    if let error = editor.session.error { throw EngineError(message: error) }
    frame.layoutSubtreeIfNeeded()
  }

  private func save(_ name: String) throws {
    try autoreleasepool {
      frame.layoutSubtreeIfNeeded()
      guard editor.window?.isVisible == false, !NSApp.isActive,
        let bitmap = NSBitmapImageRep(
          bitmapDataPlanes: nil, pixelsWide: 1720, pixelsHigh: 1480, bitsPerSample: 8,
          samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
          bytesPerRow: 0, bitsPerPixel: 0)
      else { throw EngineError(message: "Cannot prepare an offscreen bitmap") }
      bitmap.size = frame.bounds.size
      frame.cacheDisplay(in: frame.bounds, to: bitmap)
      guard let data = bitmap.representation(using: .png, properties: [:]) else {
        throw EngineError(message: "Cannot encode frame \(name)")
      }
      try data.write(to: output.appendingPathComponent(name + ".png"), options: .atomic)
    }
  }

  private func control<T: NSControl>(_ type: T.Type, matching test: (T) -> Bool) throws -> T {
    func find(in view: NSView) -> T? {
      if let control = view as? T, test(control) { return control }
      for child in view.subviews {
        if let match = find(in: child) { return match }
      }
      return nil
    }
    guard let control = find(in: frame), control.isEnabled else {
      throw EngineError(message: "Cannot find an enabled \(type) for the selected tool")
    }
    return control
  }

  private func slider(maximum: Double, value: Double) throws {
    let slider = try control(NSSlider.self) { $0.maxValue == maximum }
    slider.doubleValue = value
    guard slider.sendAction(slider.action, to: slider.target) else {
      throw EngineError(message: "Cannot set the tool slider")
    }
  }

  private func mouse(_ type: NSEvent.EventType, at pixel: CGPoint) throws {
    let canvas = editor.canvas
    let location = canvas.convert(canvas.transform.screen(pixel), to: nil)
    guard let event = NSEvent.mouseEvent(
      with: type, location: location, modifierFlags: [], timestamp: 0,
      windowNumber: editor.window?.windowNumber ?? 0, context: nil, eventNumber: 0,
      clickCount: 1, pressure: 1)
    else { throw EngineError(message: "Cannot construct a canvas event") }
    switch type {
    case .leftMouseDown: canvas.mouseDown(with: event)
    case .leftMouseDragged: canvas.mouseDragged(with: event)
    case .leftMouseUp: canvas.mouseUp(with: event)
    default: canvas.mouseMoved(with: event)
    }
  }

  private func move(_ name: String, from start: CGPoint, to end: CGPoint, dragging: Bool) throws {
    if dragging { try mouse(.leftMouseDown, at: start) }
    for index in 1...24 {
      let t = (1 - cos(.pi * CGFloat(index) / 24)) / 2
      let point = CGPoint(x: start.x + t * (end.x - start.x), y: start.y + t * (end.y - start.y))
      try mouse(dragging ? .leftMouseDragged : .mouseMoved, at: point)
      try save(String(format: "%@-%03d", name, index))
    }
    if dragging { try mouse(.leftMouseUp, at: end) }
  }

  private func record(_ targets: Targets) async throws {
    let box = targets.mosaic
    editor.selectTool(.mosaic)
    try slider(maximum: 96, value: 19)
    try save("start")
    try move("mosaic", from: CGPoint(x: box[0], y: box[1]),
      to: CGPoint(x: box[0] + box[2], y: box[1] + box[3]), dragging: true)
    try save("selected")
    let apply = try control(NSButton.self) { $0.title == localized("Apply mosaic") }
    guard apply.sendAction(apply.action, to: apply.target) else {
      throw EngineError(message: "Cannot apply mosaic")
    }
    try await settle()
    try save("mosaic")

    editor.selectTool(.highlight)
    try slider(maximum: 100, value: 94)
    try slider(maximum: 220.0 / 255, value: 0.40)
    try save("brush")
    let stroke = targets.highlight
    try move("highlight", from: CGPoint(x: stroke[0], y: stroke[1]),
      to: CGPoint(x: stroke[2], y: stroke[3]), dragging: true)
    try await settle()
    try save("highlight")

    editor.canvas.forgetPointer()
    editor.selectTool(.eyedropper)
    try save("eyedropper")
    let x = CGFloat(targets.pick[0]) + 0.5, y = CGFloat(targets.pick[1]) + 0.5
    let pick = CGPoint(x: x, y: y)
    try move("pick", from: CGPoint(x: x + (x > 300 ? -212 : 212), y: y + (y > 100 ? -42 : 42)),
      to: pick, dragging: false)
    try mouse(.leftMouseDown, at: pick)
    try mouse(.leftMouseUp, at: pick)
    guard editor.canvas.pin == PixelPoint(x: targets.pick[0], y: targets.pick[1]),
      editor.canvas.subviews.contains(where: { $0 is LoupeView && !$0.isHidden })
    else { throw EngineError(message: "The eyedropper did not pin the requested pixel") }
    try save("pick")
  }
}
