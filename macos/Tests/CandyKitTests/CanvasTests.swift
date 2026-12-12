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

    let event = try #require(
      CGEvent(
        scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1,
        wheel1: 12, wheel2: 0, wheel3: 0))
    let scroll = try #require(NSEvent(cgEvent: event))
    canvas.scrollWheel(with: scroll)
    #expect(canvas.zoom == nil && canvas.pan == .zero)
    canvas.enabled = true
    canvas.scrollWheel(with: scroll)
    #expect(canvas.zoom != nil)
  }
}
