import AppKit
import Testing

@testable import CandyKit

extension SessionTests {
  func mouse(_ type: NSEvent.EventType, _ canvas: CanvasView, at pixel: CGPoint) throws {
    let point = canvas.convert(canvas.transform.screen(pixel), to: nil)
    let event = try #require(
      NSEvent.mouseEvent(
        with: type, location: point, modifierFlags: [], timestamp: 0,
        windowNumber: canvas.window?.windowNumber ?? 0, context: nil, eventNumber: 0,
        clickCount: 1, pressure: 1))
    switch type {
    case .leftMouseDown: canvas.mouseDown(with: event)
    case .leftMouseDragged: canvas.mouseDragged(with: event)
    case .leftMouseUp: canvas.mouseUp(with: event)
    default: canvas.mouseMoved(with: event)
    }
  }
  func key(_ code: UInt16, _ canvas: CanvasView, shift: Bool = false) throws {
    let event = try #require(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: shift ? .shift : [], timestamp: 0,
        windowNumber: canvas.window?.windowNumber ?? 0, context: nil, characters: "",
        charactersIgnoringModifiers: "", isARepeat: false, keyCode: code))
    canvas.keyDown(with: event)
  }

  private func loadedEditor() throws -> EditorWindow {
    _ = NSApplication.shared
    let editor = EditorWindow()
    let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
      .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent(
        "crates/candy-macos/tests/fixtures/sample.png")
    let document = try RustDocument.open(url)
    editor.session.adopt(document, rendered: try document.render(), name: "sample.png")
    editor.window?.contentView?.layoutSubtreeIfNeeded()
    return editor
  }

  private func scrollEvent(x: Int32 = 0, y: Int32 = 0) throws -> NSEvent {
    let event = try #require(
      CGEvent(
        scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2,
        wheel1: y, wheel2: x, wheel3: 0))
    return try #require(NSEvent(cgEvent: event))
  }

  @Test func detectionKeepsAnIndependentSelectionEvenAcrossDragCancellation() throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    let selection = PixelRect(x: 100, y: 100, width: 200, height: 100)
    canvas.regions.selection = selection

    // While Vision runs, the user can leave Text mosaic and adjust the selection.
    editor.selectTool(.mosaic)
    try mouse(.leftMouseDown, canvas, at: CGPoint(x: 200, y: 150))
    try mouse(.leftMouseDragged, canvas, at: CGPoint(x: 230, y: 160))
    let moved = PixelRect(x: 130, y: 110, width: 200, height: 100)
    #expect(canvas.regions.selection == moved)
    let boxes = [PixelRect(x: 40, y: 40, width: 80, height: 30)]
    editor.session.acceptDetection(.success(boxes), generation: editor.session.generation)
    #expect(canvas.regions == Regions(selection: moved, boxes: boxes))
    try key(53, canvas)
    #expect(canvas.regions == Regions(selection: selection, boxes: boxes))
    editor.selectTool(.text)
    #expect(canvas.regions.boxes == boxes && canvas.regions.active == nil)
  }

  @Test func escapeRestoresPanAndLosingFocusReleasesSpace() throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    let start = CGPoint(x: 150, y: 100)
    let end = CGPoint(x: 400, y: 200)
    let original = CGPoint(x: 8, y: -12)
    canvas.pan = original
    try key(49, canvas)
    try mouse(.leftMouseDown, canvas, at: start)
    try mouse(.leftMouseDragged, canvas, at: end)
    #expect(canvas.pan != original)
    try key(53, canvas)
    #expect(canvas.pan == original)
    try mouse(.leftMouseUp, canvas, at: start)

    // Space can be released while another window owns the keyboard.
    editor.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
    try mouse(.leftMouseDown, canvas, at: start)
    try mouse(.leftMouseDragged, canvas, at: end)
    try mouse(.leftMouseUp, canvas, at: end)
    #expect(canvas.pan == original)
    #expect(canvas.regions.selection != nil)
  }

  @Test func lockingTheCanvasCancelsDragsAndBlocksZoomUntilUnlocked() throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    editor.selectTool(.highlight)
    var committed = false
    canvas.onStroke = { _ in committed = true }
    let position = CGPoint(x: 100, y: 100)
    try mouse(.leftMouseDown, canvas, at: position)
    canvas.enabled = false
    try mouse(.leftMouseUp, canvas, at: position)
    #expect(!committed)

    let scroll = try scrollEvent(y: 12)
    canvas.scrollWheel(with: scroll)
    #expect(canvas.zoom == nil && canvas.pan == .zero)
    canvas.enabled = true
    canvas.scrollWheel(with: scroll)
    #expect(canvas.zoom != nil)
  }

  @Test func zoomStartsFromTheExactFitScaleAndKeepsThePixelUnderThePointer() throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    canvas.imageSize = CGSize(width: 10_003, height: 8_009)
    canvas.fit()
    let initial = canvas.transform
    canvas.scrollWheel(with: try scrollEvent(x: 10))
    #expect(canvas.zoom == nil && canvas.pan == .zero)
    let scroll = try scrollEvent(y: 1)
    let anchor = canvas.convert(scroll.locationInWindow, from: nil)
    let pixel = initial.image(anchor)
    canvas.scrollWheel(with: scroll)
    let expected = initial.scale * exp(scroll.scrollingDeltaY * 0.01)
    #expect(abs(canvas.transform.scale - expected) < 1e-10)
    let moved = canvas.transform.screen(pixel)
    #expect(abs(moved.x - anchor.x) < 1e-6 && abs(moved.y - anchor.y) < 1e-6)
  }

  @Test func tinyFitZoomsInTheRequestedDirectionAndKeepsANonzeroLabel() throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    canvas.setFrameSize(CGSize(width: 560, height: 180))
    canvas.imageSize = CGSize(width: 200, height: 65_535)
    canvas.fit()
    let initial = canvas.transform
    #expect(canvas.zoomPercent == 0)
    #expect(canvas.zoomDescription != 0.0.formatted(.percent.precision(.fractionLength(0))))

    let scroll = try scrollEvent(y: -1)
    let anchor = canvas.convert(scroll.locationInWindow, from: nil)
    let pixel = initial.image(anchor)
    canvas.scrollWheel(with: scroll)
    #expect(canvas.transform.scale < initial.scale)
    #expect(
      abs(canvas.transform.scale - initial.scale * exp(scroll.scrollingDeltaY * 0.01)) < 1e-10)
    let moved = canvas.transform.screen(pixel)
    #expect(abs(moved.x - anchor.x) < 1e-6 && abs(moved.y - anchor.y) < 1e-6)
    canvas.scrollWheel(with: try scrollEvent(y: 1))
    #expect(abs(canvas.transform.scale - initial.scale) < 1e-10)

    canvas.scrollWheel(with: try scrollEvent(y: -10_000))
    let minimum = canvas.transform.scale
    #expect(minimum > 0 && minimum * canvas.imageSize.height >= 1)
    #expect(canvas.zoomDescription != 0.0.formatted(.percent.precision(.fractionLength(0))))
    canvas.scrollWheel(with: scroll)
    #expect(canvas.transform.scale == minimum)
    canvas.scrollWheel(with: try scrollEvent(y: 1))
    #expect(canvas.transform.scale > minimum)
  }

  @Test(arguments: [false, true])
  func textBoxesRequireADragAndCancelledDragsRestoreTheActiveBox(hasBox: Bool) throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    editor.selectTool(.text)
    let original =
      hasBox
      ? Regions(boxes: [PixelRect(x: 20, y: 30, width: 100, height: 40)], active: 0)
      : Regions()
    canvas.regions = original
    let start = CGPoint(x: 400, y: 200)
    try mouse(.leftMouseDown, canvas, at: start)
    #expect(canvas.regions.boxes == original.boxes)
    try mouse(.leftMouseUp, canvas, at: start)
    #expect(canvas.regions == original)

    try mouse(.leftMouseDown, canvas, at: start)
    try mouse(.leftMouseDragged, canvas, at: CGPoint(x: 401, y: 201))
    try mouse(.leftMouseUp, canvas, at: start)
    #expect(canvas.regions == original)

    try mouse(.leftMouseDown, canvas, at: start)
    try key(53, canvas)
    #expect(canvas.regions == original)
    try mouse(.leftMouseUp, canvas, at: start)

    let end = CGPoint(x: 500, y: 250)
    try mouse(.leftMouseDown, canvas, at: start)
    try mouse(.leftMouseDragged, canvas, at: end)
    #expect(canvas.regions.boxes.count == original.boxes.count + 1)
    #expect(canvas.regions.active == original.boxes.count)
    #expect(canvas.regions.boxes.last == PixelRect(x: 400, y: 200, width: 100, height: 50))
    try key(53, canvas)
    #expect(canvas.regions == original)
    try mouse(.leftMouseUp, canvas, at: end)
    #expect(canvas.regions == original)
  }

  @Test(arguments: [Tool.select, .text])
  func resizingSmallBoxesUsesTheClosestHandleAndKeepsTheOppositePixel(tool: Tool) throws {
    let editor = try loadedEditor()
    defer { editor.session.invalidate() }
    let canvas = editor.canvas
    editor.selectTool(tool)
    canvas.zoom = 0.73
    // All four corners are within the 9 pt hit radius.
    let box = PixelRect(x: 121, y: 111, width: 4, height: 3)
    canvas.regions = tool == .text ? Regions(boxes: [box], active: 0) : Regions(selection: box)
    let end = CGPoint(x: 150.5, y: 132.5)
    try mouse(.leftMouseDown, canvas, at: CGPoint(x: 125, y: 114))
    try mouse(.leftMouseDragged, canvas, at: end)
    try mouse(.leftMouseUp, canvas, at: end)
    #expect(canvas.regions.selected(tool) == PixelRect(x: 121, y: 111, width: 30, height: 22))
  }
}
