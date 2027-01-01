import AppKit
import UniformTypeIdentifiers

@MainActor
final class EditorWindow: NSWindowController, NSWindowDelegate, NSToolbarDelegate,
  NSMenuItemValidation, NSTextFieldDelegate
{
  let session: DocumentSession
  let canvas = CanvasView()
  var onClosed: (() -> Void)?
  var onExtract: ((RustDocument, RenderedDocument, String) -> Void)?
  var onOpen: (([URL]) -> Void)?
  private let options = NSStackView()
  private let status = NSTextField(labelWithString: localized("Ready"))
  private let progress = NSProgressIndicator()
  private let dismiss = NSButton(title: localized("Dismiss"), target: nil, action: nil)
  private let empty = NSStackView()
  private let tools = NSSegmentedControl(
    images: Tool.allCases.map {
      NSImage(systemSymbolName: $0.symbol, accessibilityDescription: $0.title) ?? NSImage()
    }, trackingMode: .selectOne, target: nil, action: nil)
  private var actionButtons: [NSButton] = []
  private var tool: Tool = .select
  private var block: Double = 12
  private var brushWidth: Double = 28
  private var opacity: Double = 0.4
  private var color = NSColor.systemYellow
  private var background = NSColor.white
  private var widthField: NSTextField?
  private var heightField: NSTextField?
  private weak var editedDimension: NSTextField?
  private var ratio: NSButton?
  private var colorWell: NSColorWell?
  private var slider: NSSlider?
  private var alphaSlider: NSSlider?
  private var sliderValues: [(NSSlider, NSTextField)] = []
  private var swatch: SwatchView?
  private var hexButton: NSButton?
  private var rgbButton: NSButton?
  var interactionBlocked = false { didSet { refresh() } }
  private var documentActionsEnabled: Bool { session.ready && !prompting && !interactionBlocked }
  private var regionActionsEnabled: Bool {
    documentActionsEnabled && !(tool == .text && session.detecting)
  }
  private(set) var prompting = false
  private var allowClose = false
  private var shownRevision: UInt64?
  private var shownSize = CGSize.zero
  private var userSized = false
  private var showWhenLoaded = false

  init(session: DocumentSession = DocumentSession()) {
    self.session = session
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 1120, height: 780),
      styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false
    )
    window.title = "Candy"
    window.tabbingIdentifier = "me.told.candy.app.image"
    window.tabbingMode = .automatic
    window.isReleasedWhenClosed = false
    super.init(window: window)
    window.delegate = self
    window.center()
    let toolbar = NSToolbar(identifier: "CandyTools")
    toolbar.delegate = self
    toolbar.displayMode = .iconOnly
    toolbar.allowsUserCustomization = false
    window.toolbar = toolbar
    window.toolbarStyle = .unified
    // A content minimum: `minSize` would be converted with the titlebar height before the
    // toolbar lays out, which later adds 24 pt. 560 pt keeps the tool selector and
    // primary Text mosaic actions visible; the contextual strip scrolls if needed.
    window.contentMinSize = NSSize(width: 560, height: 268)
    tools.target = self
    tools.action = #selector(changeTool)
    tools.selectedSegment = 0
    tools.setAccessibilityLabel(localized("Editing tool"))
    for tool in Tool.allCases { tools.setToolTip(tool.title, forSegment: tool.rawValue) }
    buildContent()
    configureOptions()
    session.onChange = { [weak self] in self?.refresh() }
    session.onRegions = { [weak self] regions in self?.canvas.receiveTextRegions(regions) }
    canvas.onChange = { [weak self] in self?.refreshStatus() }
    canvas.onClearTextRegions = { [weak self] in
      guard let self else { return }
      self.session.message = localized("Text regions cleared")
      self.refreshStatus()
    }
    canvas.onStroke = { [weak self] points in
      guard let self, self.documentActionsEnabled, let c = self.color.usingColorSpace(.sRGB) else {
        return
      }
      self.session.apply(
        .highlight(
          points, Float(self.brushWidth),
          [
            UInt8((c.redComponent * 255).rounded()), UInt8((c.greenComponent * 255).rounded()),
            UInt8((c.blueComponent * 255).rounded()), UInt8((self.opacity * 255).rounded()),
          ]))
    }
    refresh()
  }
  required init?(coder: NSCoder) { fatalError("Programmatic window") }
  func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    [.init("tools"), .flexibleSpace]
  }
  func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    [.flexibleSpace, .init("tools"), .flexibleSpace]
  }
  func toolbar(
    _ toolbar: NSToolbar, itemForItemIdentifier id: NSToolbarItem.Identifier,
    willBeInsertedIntoToolbar: Bool
  ) -> NSToolbarItem? {
    guard id.rawValue == "tools" else { return nil }
    let item = NSToolbarItem(itemIdentifier: id)
    item.label = localized("Tools")
    item.view = tools
    return item
  }
  private func buildContent() {
    guard let content = window?.contentView else { return }
    options.orientation = .horizontal
    options.spacing = 10
    options.edgeInsets = NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12)
    options.alignment = .centerY
    let scroller = NSScrollView()
    scroller.drawsBackground = false
    scroller.hasHorizontalScroller = true
    scroller.autohidesScrollers = true
    scroller.documentView = options
    options.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      options.leadingAnchor.constraint(equalTo: scroller.contentView.leadingAnchor),
      options.topAnchor.constraint(equalTo: scroller.contentView.topAnchor),
      options.heightAnchor.constraint(equalTo: scroller.contentView.heightAnchor),
    ])
    let bottom = NSStackView()
    bottom.orientation = .horizontal
    bottom.spacing = 8
    bottom.edgeInsets = NSEdgeInsets(top: 6, left: 12, bottom: 6, right: 12)
    status.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
    status.lineBreakMode = .byTruncatingMiddle
    progress.style = .spinning
    progress.controlSize = .small
    progress.isDisplayedWhenStopped = false
    dismiss.target = self
    dismiss.action = #selector(dismissError)
    dismiss.bezelStyle = .rounded
    dismiss.controlSize = .small
    bottom.addArrangedSubview(status)
    bottom.addArrangedSubview(progress)
    bottom.addArrangedSubview(dismiss)
    status.setContentHuggingPriority(.defaultLow, for: .horizontal)
    let line = NSBox()
    line.boxType = .separator
    for view in [scroller, canvas, line, bottom] {
      view.translatesAutoresizingMaskIntoConstraints = false
      content.addSubview(view)
    }
    NSLayoutConstraint.activate([
      scroller.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      scroller.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      scroller.topAnchor.constraint(equalTo: content.topAnchor),
      scroller.heightAnchor.constraint(equalToConstant: 54),
      canvas.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      canvas.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      canvas.topAnchor.constraint(equalTo: scroller.bottomAnchor),
      canvas.bottomAnchor.constraint(equalTo: line.topAnchor),
      line.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      line.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      line.bottomAnchor.constraint(equalTo: bottom.topAnchor),
      bottom.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      bottom.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      bottom.bottomAnchor.constraint(equalTo: content.bottomAnchor),
      bottom.heightAnchor.constraint(equalToConstant: 32),
    ])
    empty.orientation = .vertical
    empty.spacing = 12
    empty.translatesAutoresizingMaskIntoConstraints = false
    let hint = NSTextField(labelWithString: localized("Open an image, or drop one here."))
    empty.addArrangedSubview(hint)
    let open = NSButton(
      title: localized("Open image…"), target: nil,
      action: #selector(CandyApplication.openDocument(_:)))
    open.bezelStyle = .rounded
    empty.addArrangedSubview(open)
    canvas.addSubview(empty)
    NSLayoutConstraint.activate([
      empty.centerXAnchor.constraint(equalTo: canvas.centerXAnchor),
      empty.centerYAnchor.constraint(equalTo: canvas.centerYAnchor),
    ])
    canvas.setAccessibilityElement(true)
    canvas.setAccessibilityRole(.image)
    canvas.setAccessibilityLabel(localized("Image canvas"))
    window?.registerForDraggedTypes([.fileURL])
  }
  private func label(_ title: String) {
    let l = NSTextField(labelWithString: title)
    l.font = .systemFont(ofSize: 12)
    options.addArrangedSubview(l)
  }
  @discardableResult private func button(_ title: String, _ action: Selector) -> NSButton {
    let b = NSButton(title: title, target: self, action: action)
    b.bezelStyle = .rounded
    options.addArrangedSubview(b)
    actionButtons.append(b)
    return b
  }
  private func addSlider(
    _ value: Double, _ min: Double, _ max: Double, _ action: Selector, title: String
  ) -> NSSlider {
    let s = NSSlider(value: value, minValue: min, maxValue: max, target: self, action: action)
    s.widthAnchor.constraint(equalToConstant: 115).isActive = true
    s.setAccessibilityLabel(title)
    s.toolTip = title
    options.addArrangedSubview(s)
    let readout = NSTextField(labelWithString: "")
    readout.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
    readout.alignment = .right
    readout.widthAnchor.constraint(equalToConstant: 36).isActive = true
    options.addArrangedSubview(readout)
    sliderValues.append((s, readout))
    updateSliderValues()
    return s
  }
  private func updateSliderValues() {
    for (slider, readout) in sliderValues {
      readout.stringValue =
        slider.maxValue <= 1
        ? "\(Int((slider.doubleValue * 100).rounded()))%" : "\(Int(slider.doubleValue.rounded()))"
    }
  }
  /// A color value that copies itself when clicked: one control, so a value and its copy
  /// action cannot be mistaken for a neighbor's. It is at least as wide as `widest`, the
  /// widest opaque value, so the strip moves only for the rarer values with alpha.
  private func copyButton(_ title: String, _ action: Selector, widest: String) -> NSButton {
    let b = button(widest, action)
    b.font = .monospacedDigitSystemFont(ofSize: 12, weight: .regular)
    b.image = NSImage(systemSymbolName: "doc.on.doc", accessibilityDescription: nil)
    b.imagePosition = .imageTrailing
    b.toolTip = title
    b.setAccessibilityLabel(title)
    b.widthAnchor.constraint(greaterThanOrEqualToConstant: b.intrinsicContentSize.width)
      .isActive = true
    return b
  }
  private func field(_ value: Int, title: String) -> NSTextField {
    let f = NSTextField(string: String(value))
    f.widthAnchor.constraint(equalToConstant: 76).isActive = true
    f.delegate = self
    f.setAccessibilityLabel(title)
    options.addArrangedSubview(f)
    return f
  }
  private func configureOptions() {
    for view in options.arrangedSubviews {
      options.removeArrangedSubview(view)
      view.removeFromSuperview()
    }
    actionButtons = []
    sliderValues = []
    widthField = nil
    heightField = nil
    editedDimension = nil
    ratio = nil
    colorWell = nil
    slider = nil
    alphaSlider = nil
    swatch = nil
    hexButton = nil
    rgbButton = nil
    switch tool {
    case .select:
      label(localized("Drag a region. Move it or adjust its corners."))
      button(localized("Extract to new image"), #selector(extractSelection))
    case .mosaic:
      label(localized("Block px"))
      slider = addSlider(
        block, 2, 96, #selector(blockChanged), title: localized("Mosaic block size in pixels"))
      button(localized("Apply mosaic"), #selector(applyTool))
    case .highlight:
      let well = NSColorWell()
      well.color = color
      well.target = self
      well.action = #selector(colorChanged)
      well.setAccessibilityLabel(localized("Highlight color"))
      options.addArrangedSubview(well)
      colorWell = well
      label(localized("Width px"))
      slider = addSlider(
        brushWidth, 2, 100, #selector(brushChanged), title: localized("Highlight width in pixels"))
      label(localized("Opacity"))
      alphaSlider = addSlider(
        opacity, 16.0 / 255, 220.0 / 255, #selector(brushChanged),
        title: localized("Highlight opacity"))
    case .text:
      let detect = button(localized("Detect text"), #selector(toggleTextDetection))
      detect.widthAnchor.constraint(greaterThanOrEqualToConstant: detect.intrinsicContentSize.width)
        .isActive = true
      button(localized("Apply to selected"), #selector(applySelectedTextRegion))
      button(localized("Apply to all"), #selector(applyTool))
      label(localized("Block px"))
      slider = addSlider(
        block, 2, 96, #selector(blockChanged), title: localized("Text mosaic block size in pixels"))
      button(localized("Remove box"), #selector(removeBox))
    case .resize:
      label(localized("Width"))
      widthField = field(session.state?.width ?? 1, title: localized("Width in pixels"))
      label(localized("Height"))
      heightField = field(session.state?.height ?? 1, title: localized("Height in pixels"))
      let r = NSButton(
        checkboxWithTitle: localized("Keep ratio"), target: self, action: #selector(updateRatio))
      r.state = .on
      options.addArrangedSubview(r)
      ratio = r
      button(localized("Apply resize"), #selector(applyTool))
      let left = button(localized("Rotate left"), #selector(rotateLeft))
      let right = button(localized("Rotate right"), #selector(rotateRight))
      for (b, symbol, tip) in [
        (left, "rotate.left", localized("Rotate 90° counterclockwise")),
        (right, "rotate.right", localized("Rotate 90° clockwise")),
      ] {
        b.image = NSImage(systemSymbolName: symbol, accessibilityDescription: tip)
        b.imagePosition = .imageOnly
        b.toolTip = tip
        b.setAccessibilityLabel(tip)
      }
    case .flatten:
      label(localized("Replace transparency with"))
      let well = NSColorWell()
      well.color = background
      well.target = self
      well.action = #selector(colorChanged)
      well.setAccessibilityLabel(localized("Background color"))
      options.addArrangedSubview(well)
      colorWell = well
      button(localized("Flatten alpha"), #selector(applyTool))
    case .eyedropper:
      let chip = SwatchView()
      options.addArrangedSubview(chip)
      swatch = chip
      // Each format is a name and one button. "d" is the widest hexadecimal digit.
      label(localized("Hex"))
      let hex = copyButton(localized("Copy hex"), #selector(copyHex), widest: "#dddddd")
      label(localized("RGB"))
      let rgb = copyButton(localized("Copy RGB"), #selector(copyRGB), widest: "000, 000, 000")
      let hint = NSTextField(
        labelWithString: localized("Click to pin a pixel. Arrow keys move it one pixel."))
      hint.font = .systemFont(ofSize: 12)
      hint.textColor = .secondaryLabelColor
      options.addArrangedSubview(hint)
      // A wider gap after each button keeps a name with its own value.
      for button in [hex, rgb] { options.setCustomSpacing(18, after: button) }
      hexButton = hex
      rgbButton = rgb
    }
    refresh()
  }
  func selectTool(_ next: Tool) {
    guard !prompting, !interactionBlocked, !session.busy else { return }
    tool = next
    tools.selectedSegment = next.rawValue
    canvas.tool = next
    configureOptions()
    // Arrow keys move the pin as soon as the tool is chosen, without a click first.
    if next == .eyedropper { window?.makeFirstResponder(canvas) }
  }
  @objc private func changeTool() {
    if let tool = Tool(rawValue: tools.selectedSegment) { selectTool(tool) }
  }
  @objc func chooseTool(_ sender: NSMenuItem) {
    if let tool = Tool(rawValue: sender.tag) { selectTool(tool) }
  }
  @objc private func blockChanged() {
    block = slider?.doubleValue.rounded() ?? 12
    updateSliderValues()
  }
  @objc private func brushChanged() {
    brushWidth = slider?.doubleValue ?? 28
    opacity = alphaSlider?.doubleValue ?? 0.4
    canvas.brushWidth = brushWidth
    canvas.brushColor = color.withAlphaComponent(opacity)
    updateSliderValues()
  }
  @objc private func colorChanged() {
    if tool == .flatten {
      background = colorWell?.color ?? .white
    } else {
      color = colorWell?.color ?? .systemYellow
      brushChanged()
    }
  }
  func controlTextDidChange(_ notification: Notification) {
    guard let field = notification.object as? NSTextField,
      field === widthField || field === heightField
    else { return }
    editedDimension = field
    updateRatio()
  }
  /// Use the last actual edit when re-enabling Keep ratio. Merely tabbing through
  /// the rounded result must never feed it back into the user's original value.
  @objc private func updateRatio() {
    guard ratio?.state == .on, let state = session.state, let editedDimension,
      let value = UInt32(editedDimension.stringValue), value > 0, value <= 65535
    else { return }
    if editedDimension === widthField {
      heightField?.stringValue = String(
        max(1, Int((Double(value) * Double(state.height) / Double(state.width)).rounded())))
    } else {
      widthField?.stringValue = String(
        max(1, Int((Double(value) * Double(state.width) / Double(state.height)).rounded())))
    }
  }
  @objc private func applyTool() {
    guard regionActionsEnabled else { return }
    window?.makeFirstResponder(canvas)
    switch tool {
    case .mosaic: if let r = canvas.regions.selection { session.apply(.mosaic([r], UInt32(block))) }
    case .text:
      if !canvas.regions.boxes.isEmpty {
        session.apply(.mosaic(canvas.regions.boxes, UInt32(block)))
      }
    case .resize:
      guard let w = UInt32(widthField?.stringValue ?? ""),
        let h = UInt32(heightField?.stringValue ?? ""), w > 0, h > 0, w <= 65535, h <= 65535
      else {
        session.fail(
          EngineError(message: localized("Enter dimensions between 1 and 65535 pixels.")))
        return
      }
      session.apply(.resize(w, h))
    case .flatten:
      if let c = background.usingColorSpace(.sRGB) {
        session.apply(
          .flatten(
            UInt8((c.redComponent * 255).rounded()), UInt8((c.greenComponent * 255).rounded()),
            UInt8((c.blueComponent * 255).rounded())))
      }
    default: break
    }
  }
  @objc private func applySelectedTextRegion() {
    guard regionActionsEnabled, tool == .text else { return }
    window?.makeFirstResponder(canvas)
    canvas.cancel()
    guard let active = canvas.regions.active, let rect = canvas.regions.selected(.text) else {
      return
    }
    var remaining = canvas.regions.boxes
    remaining.remove(at: active)
    let remainingBoxes = remaining
    session.apply(.mosaic([rect], UInt32(block))) { [weak self] in
      self?.canvas.regions = Regions(boxes: remainingBoxes)
    }
  }
  @objc private func rotateLeft() { rotate(clockwise: false) }
  @objc private func rotateRight() { rotate(clockwise: true) }
  private func rotate(clockwise: Bool) {
    guard regionActionsEnabled else { return }
    window?.makeFirstResponder(canvas)
    session.apply(.rotate(clockwise: clockwise))
  }
  @objc private func extractSelection() {
    if let r = canvas.regions.selection {
      session.extract(r) { [weak self] d, p, n in self?.onExtract?(d, p, n) }
    }
  }
  @objc private func toggleTextDetection() {
    guard regionActionsEnabled else { return }
    window?.makeFirstResponder(canvas)
    canvas.cancel()
    if canvas.regions.boxes.isEmpty {
      session.detect()
    } else {
      canvas.clearTextRegions()
    }
  }
  @objc private func copyHex() { copyText(canvas.sample?.color.hex) }
  @objc private func copyRGB() { copyText(canvas.sample?.color.decimal) }
  /// Edit ▸ Copy outside a text field: the eyedropper's color as hexadecimal text.
  @objc func copy(_ sender: Any?) { if tool == .eyedropper { copyHex() } }
  private func copyText(_ text: String?) {
    guard let text else { return }
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
    session.message = localizedFormat("Copied %@", text)
    refreshStatus()
  }
  override func cancelOperation(_ sender: Any?) { canvas.cancelOperation(sender) }
  @objc private func removeBox() { if regionActionsEnabled { canvas.regions.removeActive() } }
  @objc private func dismissError() { session.clearError() }
  @objc func undo(_ sender: Any?) {
    guard documentActionsEnabled, session.state?.canUndo == true else { return }
    session.apply(.undo)
  }
  @objc func redo(_ sender: Any?) {
    guard documentActionsEnabled, session.state?.canRedo == true else { return }
    session.apply(.redo)
  }
  @objc func actualSize(_ sender: Any?) { canvas.actualSize() }
  @objc func zoomToFit(_ sender: Any?) { canvas.fit() }
  @objc func saveDocument(_ sender: Any?) { if documentActionsEnabled { save(as: false) { _ in } } }
  @objc func saveDocumentAs(_ sender: Any?) {
    if documentActionsEnabled { save(as: true) { _ in } }
  }
  private func save(as saveAs: Bool, completion: @escaping @MainActor @Sendable (Bool) -> Void) {
    guard let window, session.ready, !prompting else {
      completion(false)
      return
    }
    if !saveAs, let url = session.output {
      session.save(url, completion: completion)
      return
    }
    prompting = true
    refresh()
    let panel = NSSavePanel()
    panel.title = localized("Save image copy")
    panel.canCreateDirectories = true
    panel.directoryURL = (session.output ?? session.source)?.deletingLastPathComponent()
    panel.nameFieldStringValue =
      session.output?.lastPathComponent
      ?? (session.source == nil
        ? session.name : (session.name as NSString).deletingPathExtension + "-edited.png")
    panel.isExtensionHidden = false
    panel.canSelectHiddenExtension = false
    let accessory = SaveFormatView(panel: panel, settings: session.saveSettings)
    panel.accessoryView = accessory
    panel.beginSheetModal(for: window) { [weak self] response in
      guard let self else {
        completion(false)
        return
      }
      self.prompting = false
      self.refresh()
      guard response == .OK, let url = panel.url else {
        completion(false)
        return
      }
      self.session.save(url, settings: accessory.settings, completion: completion)
    }
  }
  func prepareClose(_ completion: @escaping @MainActor @Sendable (Bool) -> Void) {
    guard let window, !prompting, !session.busy || session.loading else {
      completion(false)
      return
    }
    guard session.dirty else {
      completion(true)
      return
    }
    prompting = true
    refresh()
    let alert = NSAlert()
    alert.messageText = localizedFormat("Save changes to “%@”?", session.name)
    alert.informativeText = localized("Your changes will be lost if you don’t save them.")
    alert.addButton(withTitle: session.output == nil ? localized("Save copy…") : localized("Save"))
    alert.addButton(withTitle: localized("Cancel"))
    alert.addButton(withTitle: localized("Discard"))
    alert.beginSheetModal(for: window) { [weak self] response in
      guard let self else {
        completion(false)
        return
      }
      self.prompting = false
      self.refresh()
      switch response {
      case .alertFirstButtonReturn: self.save(as: false, completion: completion)
      case .alertThirdButtonReturn: completion(true)
      default: completion(false)
      }
    }
  }
  func windowShouldClose(_ sender: NSWindow) -> Bool {
    if interactionBlocked { return false }
    if allowClose { return true }
    if session.busy && !session.loading {
      session.message = localized("Wait for the current edit or save to finish.")
      refreshStatus()
      return false
    }
    prepareClose { [weak self] success in
      if success, let self {
        self.allowClose = true
        self.close()
      }
    }
    return false
  }
  func windowWillClose(_ notification: Notification) {
    showWhenLoaded = false
    session.invalidate()
    onClosed?()
  }
  func windowDidResignKey(_ notification: Notification) {
    canvas.cancelInteraction()
    canvas.forgetPointer()
  }
  func windowDidResize(_ notification: Notification) {
    canvas.needsDisplay = true
    refreshStatus()
  }
  /// Loads `url` and shows the window once the load has finished, so it appears already sized
  /// to the image, or with the error, instead of resizing in front of the user.
  func open(_ url: URL) {
    showWhenLoaded = true
    session.load(url)
  }
  func windowDidEndLiveResize(_ notification: Notification) { userSized = true }
  func windowDidChangeBackingProperties(_ notification: Notification) {
    canvas.needsDisplay = true
    refreshStatus()
  }
  /// Sizes the window for its first image so Fit shows it at Actual Size, or as large as the
  /// screen allows. Tabs share one frame, so a tabbed window keeps it, as does a full-screen
  /// window or one the user has resized.
  private func fitWindow(to image: CGSize) {
    guard let window, !userSized, !window.styleMask.contains(.fullScreen),
      (window.tabbedWindows?.count ?? 1) <= 1, let screen = window.screen ?? NSScreen.main
    else { return }
    window.contentView?.layoutSubtreeIfNeeded()
    let frame = EditorWindow.compactFrame(
      image: image, scale: screen.backingScaleFactor,
      decor: CGSize(
        width: window.frame.width - canvas.bounds.width,
        height: window.frame.height - canvas.bounds.height),
      around: window.frame, minimum: window.minSize, visible: screen.visibleFrame)
    if window.isVisible {
      window.animator().setFrame(frame, display: true)
    } else {
      window.setFrame(frame, display: false)
    }
  }
  /// A window frame whose canvas holds `image` pixels at `scale` pixels per point plus the Fit
  /// margin, shrunk proportionally to fit `visible` and centered on the current frame. `decor` is
  /// the frame space outside the canvas: titlebar, toolbar, option and status strips.
  nonisolated static func compactFrame(
    image: CGSize, scale: CGFloat, decor: CGSize, around frame: CGRect, minimum: CGSize,
    visible: CGRect
  ) -> CGRect {
    let margin = CanvasView.fitMargin
    let points = CGSize(width: image.width / scale, height: image.height / scale)
    let shrink = min(
      1, (visible.width - decor.width - margin) / points.width,
      (visible.height - decor.height - margin) / points.height)
    let size = CGSize(
      width: min(
        visible.width,
        max(minimum.width, (points.width * shrink).rounded(.up) + margin + decor.width)),
      height: min(
        visible.height,
        max(minimum.height, (points.height * shrink).rounded(.up) + margin + decor.height)))
    let x = min(max(frame.midX - size.width / 2, visible.minX), visible.maxX - size.width)
    let y = min(max(frame.midY - size.height / 2, visible.minY), visible.maxY - size.height)
    return CGRect(origin: CGPoint(x: x.rounded(), y: y.rounded()), size: size)
  }
  private func refresh() {
    window?.title = session.name
    window?.isDocumentEdited = session.dirty
    window?.representedURL = session.output ?? session.source
    empty.isHidden = session.image != nil || session.busy
    tools.isEnabled = !session.busy && !prompting && !interactionBlocked && session.state != nil
    canvas.enabled = regionActionsEnabled
    if let state = session.state, shownRevision != state.revision {
      shownRevision = state.revision
      canvas.image = session.image
      canvas.imageSize = state.size
      canvas.pixels = session.pixels
      canvas.clear()
      if shownSize != state.size {
        let first = shownSize == .zero
        shownSize = state.size
        canvas.fit()
        if first { fitWindow(to: state.size) }
        editedDimension = nil
        widthField?.stringValue = String(state.width)
        heightField?.stringValue = String(state.height)
      }
    }
    for view in options.arrangedSubviews {
      if let control = view as? NSControl { control.isEnabled = regionActionsEnabled }
    }
    refreshStatus()
    if showWhenLoaded, session.alive, !session.busy, !interactionBlocked {
      showWhenLoaded = false
      showWindow(nil)
    }
  }
  private func refreshStatus() {
    let ready = regionActionsEnabled
    for b in actionButtons {
      b.isEnabled = ready
      if b.action == #selector(extractSelection)
        || (b.action == #selector(applyTool) && tool == .mosaic)
      {
        b.isEnabled = ready && canvas.regions.selection != nil
      }
      if b.action == #selector(toggleTextDetection) {
        let hasRegions = !canvas.regions.boxes.isEmpty
        b.isEnabled = ready && !session.detecting
        b.title =
          session.detecting
          ? localized("Detecting…") : (hasRegions ? localized("Cancel") : localized("Detect text"))
        b.toolTip =
          hasRegions && !session.detecting ? localized("Clear all text regions (Esc)") : nil
      }
      if b.action == #selector(removeBox) { b.isEnabled = ready && canvas.regions.active != nil }
      if b.action == #selector(applySelectedTextRegion) {
        b.isEnabled = ready && canvas.regions.selected(.text) != nil
      }
      if b.action == #selector(applyTool), tool == .text {
        b.isEnabled = ready && !canvas.regions.boxes.isEmpty
      }
      if b.action == #selector(copyHex) || b.action == #selector(copyRGB) {
        b.isEnabled = ready && canvas.sample != nil
      }
    }
    swatch?.color = canvas.sample?.color
    hexButton?.title = canvas.sample?.color.hex ?? "–"
    rgbButton?.title = canvas.sample?.color.decimal ?? "–"
    if session.busy || session.detecting {
      progress.startAnimation(nil)
    } else {
      progress.stopAnimation(nil)
    }
    dismiss.isHidden = session.error == nil
    status.textColor = session.error == nil ? .secondaryLabelColor : .systemRed
    if let error = session.error {
      status.stringValue = error
    } else if let state = session.state {
      var parts = ["\(state.width) × \(state.height) px", canvas.zoomDescription]
      if let r = canvas.regions.selected(tool) {
        parts.append("\(r.x), \(r.y) · \(r.width) × \(r.height) px")
      }
      if tool == .text { parts.append(localizedFormat("%ld regions", canvas.regions.boxes.count)) }
      if tool == .eyedropper, let sample = canvas.sample {
        parts.append("\(sample.point.x), \(sample.point.y) · \(sample.color.hex)")
      }
      parts.append(session.message)
      status.stringValue = parts.joined(separator: "   ·   ")
    } else {
      status.stringValue = session.message
    }
    status.toolTip = status.stringValue
    canvas.setAccessibilityValue(status.stringValue)
  }
  func validateMenuItem(_ item: NSMenuItem) -> Bool {
    guard !prompting, !interactionBlocked else { return false }
    if item.action == #selector(chooseTool(_:)) {
      item.state = item.tag == tool.rawValue ? .on : .off
    }
    if item.action == #selector(undo(_:)) { return session.ready && session.state?.canUndo == true }
    if item.action == #selector(redo(_:)) { return session.ready && session.state?.canRedo == true }
    if item.action == #selector(copy(_:)) { return tool == .eyedropper && canvas.sample != nil }
    return session.ready
  }
}

extension EditorWindow: NSDraggingDestination {
  func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
    (prompting || interactionBlocked) ? [] : .copy
  }
  func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
    guard !prompting, !interactionBlocked,
      let urls = sender.draggingPasteboard.readObjects(
        forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty
    else { return false }
    onOpen?(urls)
    return true
  }
}
